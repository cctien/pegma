#![allow(clippy::unwrap_used, reason = "a test fails on the panic")]
#![cfg(unix)]
//! End-to-end: combined paper and code import, attachments, citations and queries.
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};
mod support;

const VENUE_BIB: &str = "@inproceedings{NEURIPS2024_0123,\n author = {Example, Alice and Vergés, Pere},\n booktitle = {Advances in Neural Information Processing Systems},\n title = {A \\& B: {Random} \\$Features\\$},\n year = {2024}\n}\n";

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .env("PEGMA", "test")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", dir.join("../gitconfig"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
/// Commit what the test changed by hand; Pegma commits its own changes.
fn commit_edits(dir: &Path, message: &str) {
    if !git(dir, &["status", "--porcelain"]).is_empty() {
        git(dir, &["add", "."]);
        git(dir, &["commit", "-qm", message]);
    }
}

struct Fixture {
    dir: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        // GitHub URLs resolve to a local upstream, so code imports run offline.
        let upstream = base.join("upstream");
        fs::create_dir(&upstream).unwrap();
        let root = base.join("collection");
        fs::create_dir(&root).unwrap();
        fs::write(
            base.join("gitconfig"),
            format!(
                "[user]\n\tname = Pegma Test\n\temail = test@example.invalid\n[commit]\n\tgpgsign = false\n[init]\n\tdefaultBranch = main\n[url \"{}\"]\n\tinsteadOf = https://github.com/example/random-features.git\n",
                upstream.display()
            ),
        )
        .unwrap();
        git(&upstream, &["init", "-q"]);
        fs::write(upstream.join("train.py"), "print('upstream')\n").unwrap();
        git(&upstream, &["add", "."]);
        git(&upstream, &["commit", "-qm", "Upstream"]);
        git(&root, &["init", "-q"]);
        fs::write(
            root.join("catalogue.yaml"),
            "{repositories: {}, papers: {}}\n",
        )
        .unwrap();
        fs::write(root.join(".gitignore"), "/bin/\n/fixtures/\n/requests\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "Empty collection"]);
        let fixtures = root.join("fixtures");
        fs::create_dir(&fixtures).unwrap();
        fs::write(
            fixtures.join("feed.xml"),
            include_str!("fixtures/arxiv.xml"),
        )
        .unwrap();
        fs::write(fixtures.join("download.pdf"), support::pdf()).unwrap();
        fs::write(fixtures.join("venue.bib"), VENUE_BIB).unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        let script = root.join("bin/curl");
        fs::write(
            &script,
            r#"#!/bin/sh
printf '%s\n' "$*" >> "$PEGMA_TEST_ROOT/requests"
case "$*" in
    *api.crossref.org/works/*) cat "$PEGMA_TEST_ROOT/fixtures/crossref.json"; exit ;;
    *openlibrary.org/isbn/*) printf '{"title": "Pattern Recognition (Information Science)", "publishers": ["Springer"], "publish_date": "August 17, 2006", "authors": [{"key": "/authors/OL1A"}]}'; exit ;;
    *openlibrary.org/authors/*) printf '{"name": "Chris Bishop"}'; exit ;;
    *books.google.com/books\?id=*) printf '%s' '<table id="metadata_content_table"><tr><td class="metadata_label">Title</td><td class="metadata_value"><span>Deep Learning</span><br><a href="x"><i><span>A Series</span></i></a></td></tr><tr><td class="metadata_label"><span>Authors</span></td><td class="metadata_value"><a href="x"><span>Ian Goodfellow</span></a>, <a href="x"><span>Yoshua Bengio</span></a>, <a href="x"><span>Aaron Courville</span></a></td></tr><tr><td class="metadata_label"><span>Edition</span></td><td class="metadata_value"><span>illustrated</span></td></tr><tr><td class="metadata_label"><span>Publisher</span></td><td class="metadata_value"><span>MIT Press, 2016</span></td></tr><tr><td class="metadata_label"><span>ISBN</span></td><td class="metadata_value"><span>0262035618, 9780262035613</span></td></tr></table>'; exit ;;
    *10.4230/lipics.itp.2025.12*application/x-bibtex*) printf '@inproceedings{drops, title={Proof Patterns \& Tactics}, author={Example, Alice and Tester, Bob}, booktitle={ITP}, year={2025}, doi={10.4230/LIPIcs.ITP.2025.12}}'; exit ;;
    *application/x-bibtex*) printf '@article{Doe_2025, title={Kernel Tricks for Tests}, author={Doe, Jane}, journal={Journal of Tests}, year={2025}, doi={10.1234/kt}}'; exit ;;
esac
out=''
url=''
while [ "$#" -gt 0 ]; do
    if [ "$1" = --output ]; then
        out="$2"
        shift
    elif [ "${1#https://}" != "$1" ]; then
        url="$1"
    fi
    shift
done
case "$url" in
    https://drops.dagstuhl.de/entities/document/10.4230/lipics.itp.2025.12) cat "$PEGMA_TEST_ROOT/fixtures/dagstuhl.html"; exit ;;
    https://proceedings.mlr.press/v306/islam26a.html) cat "$PEGMA_TEST_ROOT/fixtures/pmlr.html"; exit ;;
    https://blog.example.org/*) cat "$PEGMA_TEST_ROOT/fixtures/page.html"; exit ;;
    */login) printf '{"token":"t"}'; exit ;;
    */notes\?ids=*) cat "$PEGMA_TEST_ROOT/fixtures/openreview-notes.json"; exit ;;
    */notes\?id=*) printf '{"notes":[{"content":{"title":{"value":"A & B: Random Features"},"authors":{"value":["Alice Example","Pere Vergés"]},"abstract":{"value":"Code at https://github.com/example/rf."},"venue":{"value":"ICLR 2024 poster"},"_bibtex":{"value":"@inproceedings{example2024random, title={A & B: Random Features}, author={Alice Example and Pere Vergés}, booktitle={The Twelfth International Conference on Learning Representations}, year={2024}}"}}}]}'; exit ;;
    */src/*) printf '404'; exit ;;
    *-Bibtex.bib) cat "$PEGMA_TEST_ROOT/fixtures/venue.bib"; exit ;;
esac
if [ -n "$out" ]; then
    cp "$PEGMA_TEST_ROOT/fixtures/download.pdf" "$out"
    exit
fi
cat "$PEGMA_TEST_ROOT/fixtures/feed.xml"
"#,
        )
        .unwrap();
        fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir }
    }
    fn root(&self) -> PathBuf {
        self.dir.path().join("collection")
    }
    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &[])
    }
    fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut paths = vec![self.root().join("bin")];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        Command::new(env!("CARGO_BIN_EXE_pegma"))
            .env("PEGMA_BROWSER", "none")
            .args(args)
            .current_dir(self.root())
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("PEGMA_TEST_ROOT", self.root())
            .env("XDG_CACHE_HOME", self.root().join(".git/test-cache"))
            .env("XDG_CONFIG_HOME", self.root().join(".git/test-config"))
            .env("GIT_CONFIG_GLOBAL", self.dir.path().join("gitconfig"))
            .env_remove("OPENREVIEW_USERNAME")
            .env_remove("OPENREVIEW_PASSWORD")
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "pegma {args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
    fn catalogue(&self) -> serde_json::Value {
        serde_yaml::from_str(&fs::read_to_string(self.root().join("catalogue.yaml")).unwrap())
            .unwrap()
    }
}

#[test]
fn paper_and_code_import_together_then_attach_upgrade_and_query() {
    let f = Fixture::new();
    // URLs may come in any order.
    let preview = f.ok(&[
        "add",
        "https://github.com/example/random-features",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Example",
        "--dry-run",
    ]);
    assert!(preview.contains("Code: https://github.com/example/random-features.git → code/example_random-features linked to example2023_a_b_random as reference (preview)"));
    let alone = f.ok(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Example",
        "--dry-run",
    ]);
    assert!(alone.contains("found in arXiv comment"), "{alone}");
    assert!(!f.root().join("papers").exists());

    // A dirty tree is refused before any download.
    fs::write(f.root().join("scratch.txt"), "dirty").unwrap();
    let requests = || {
        fs::read_to_string(f.root().join("requests"))
            .unwrap()
            .lines()
            .count()
    };
    let before = requests();
    let dirty = f.run(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "https://github.com/example/random-features",
        "--method",
        "Example",
    ]);
    assert!(!dirty.status.success());
    assert_eq!(requests(), before);
    fs::remove_file(f.root().join("scratch.txt")).unwrap();

    let out = f.ok(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Example",
        "https://github.com/example/random-features",
        "--role",
        "official",
    ]);
    assert!(
        out.contains("Added example2023_a_b_random.")
            && out.contains("Committed example2023_a_b_random."),
        "{out}"
    );
    assert!(
        out.contains("Paper: example2023_a_b_random (role: official)"),
        "{out}"
    );
    let log = git(&f.root(), &["log", "--format=%s"]);
    assert!(log.contains("Add example2023_a_b_random paper"));
    assert!(log.contains("Register example_random-features code and paper relationships"));
    assert!(git(&f.root(), &["status", "--porcelain"]).is_empty());
    assert_eq!(
        fs::read_to_string(f.root().join("code/example_random-features/train.py")).unwrap(),
        "print('upstream')\n"
    );
    let c = f.catalogue();
    assert_eq!(
        c["papers"]["example2023_a_b_random"]["implementations"][0],
        serde_json::json!({"repository": "example_random-features", "role": "official"})
    );

    // Proceedings pages give the PDF, the venue label and a sources entry.
    let page = "https://proceedings.neurips.cc/paper_files/paper/2024/hash/0123456789abcdef0123456789abcdef-Abstract-Conference.html";
    let attached = f.ok(&["attach", "example2023_a_b_random", page]);
    assert!(
        attached.contains("pegma bib --upgrade example2023_a_b_random"),
        "{attached}"
    );
    let c = f.catalogue();
    let doc = &c["papers"]["example2023_a_b_random"]["documents"][1];
    assert_eq!(doc["version"], "NeurIPS 2024");
    assert_eq!(doc["venue"], "NeurIPS 2024");
    assert_eq!(
        c["papers"]["example2023_a_b_random"]["venue"],
        "NeurIPS 2024"
    );
    assert_eq!(
        doc["path"],
        "papers/example2023_a_b_random/A & B - {Random} $Features$ - published - NeurIPS 2024.pdf"
    );
    assert!(doc["downloaded"].as_str().unwrap().len() == 10);
    assert_eq!(
        c["papers"]["example2023_a_b_random"]["sources"]["proceedings"],
        page
    );
    assert!(
        f.ok(&["attach", "example2023_a_b_random", page])
            .contains("already attached")
    );
    // A distinct copy at an occupied venue needs its own label.
    let mut camera_ready = support::pdf();
    camera_ready.extend_from_slice(b"\n% camera-ready copy\n");
    fs::write(f.dir.path().join("camera-ready.pdf"), camera_ready).unwrap();
    let local = f.dir.path().join("camera-ready.pdf");
    assert!(
        !f.run(&["attach", "example2023_a_b_random", local.to_str().unwrap()])
            .status
            .success()
    );
    f.ok(&[
        "attach",
        "example2023_a_b_random",
        local.to_str().unwrap(),
        "--version",
        "KDD 2023 camera-ready",
    ]);
    assert!(local.exists());
    assert!(
        f.root()
            .join(
                "papers/example2023_a_b_random/A & B - {Random} $Features$ - published - KDD 2023 camera-ready.pdf"
            )
            .is_file()
    );
    // OpenReview needs credentials, which reach curl on stdin, never as arguments.
    let forum = "https://openreview.net/forum?id=AbC123";
    let refused = f.run(&["attach", "example2023_a_b_random", forum]);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("OPENREVIEW_USERNAME"));
    let signed_in = f.run_with(
        &["attach", "example2023_a_b_random", forum],
        &[
            ("OPENREVIEW_USERNAME", "me@example.org"),
            ("OPENREVIEW_PASSWORD", "s3cret-pw"),
        ],
    );
    let out = String::from_utf8_lossy(&signed_in.stdout);
    assert!(signed_in.status.success(), "{out}");
    assert!(
        out.contains("OpenReview: A & B: Random Features (ICLR 2024 poster)"),
        "{out}"
    );
    assert!(out.contains("Warning: the catalogue title is"), "{out}");
    assert!(
        f.root()
            .join(
                "papers/example2023_a_b_random/A & B - {Random} $Features$ - published - ICLR 2024.pdf"
            )
            .is_file()
    );
    assert_eq!(
        f.catalogue()["papers"]["example2023_a_b_random"]["sources"]["openreview"],
        forum
    );
    let requests = fs::read_to_string(f.root().join("requests")).unwrap();
    assert!(requests.contains("api2.openreview.net/login"));
    assert!(!requests.contains("s3cret-pw") && !requests.contains("Bearer"));
    assert!(f.ok(&["list", "--published", "--ids"]) == "example2023_a_b_random\n");
    commit_edits(&f.root(), "Attach");

    // The citation upgrade keeps the cite key and arXiv identity.
    assert!(
        f.ok(&["bib", "--upgrade", "--dry-run", "example2023_a_b_random"])
            .contains("@inproceedings{example2023_a_b_random,")
    );
    f.ok(&["bib", "--upgrade", "example2023_a_b_random"]);
    let bib =
        fs::read_to_string(f.root().join("papers/example2023_a_b_random/citation.bib")).unwrap();
    assert!(
        bib.starts_with("@inproceedings{example2023_a_b_random,\n"),
        "{bib}"
    );
    assert!(bib.contains("booktitle = {Advances in Neural Information Processing Systems}"));
    assert!(bib.contains("eprint = {2305.17310}"));
    assert!(
        f.ok(&["bib", "--upgrade", "example2023_a_b_random"])
            .contains("already cites a published version")
    );
    assert_eq!(f.ok(&["bib"]), bib);

    let shown: serde_json::Value =
        serde_json::from_str(&f.ok(&["show", "example2023_a_b_random", "--json", "--relative"]))
            .unwrap();
    assert_eq!(shown["code"][0]["id"], "example_random-features");
    assert_eq!(shown["code"][0]["path"], "code/example_random-features");
    assert!(
        f.ok(&["list", "--repository", "example_random-features"])
            .starts_with("example2023_a_b_random  ")
    );
    let found = f.ok(&["grep", "unicode"]);
    assert!(
        found.starts_with("example2023_a_b_random:abstract:An abstract with Unicode"),
        "{found}"
    );
    assert!(
        !f.root()
            .join("papers/example2023_a_b_random/README.md")
            .exists()
    );
    assert_eq!(
        f.run(&["grep", "no-such-text-anywhere"]).status.code(),
        Some(1)
    );
    assert!(
        f.ok(&["find-code", "example2023_a_b_random"])
            .contains("No GitHub links")
    );
}

#[test]
fn the_store_commits_each_change_unless_it_had_others() {
    let f = Fixture::new();
    // Other changes in the store: Pegma's are left uncommitted with them.
    fs::write(f.root().join("draft.md"), "unrelated edits").unwrap();
    let out = f.ok(&["add", "https://arxiv.org/abs/2305.17310", "--method", "RF"]);
    assert!(out.contains("had uncommitted changes"), "{out}");
    assert_eq!(
        git(&f.root(), &["log", "-1", "--format=%s"]),
        "Empty collection\n"
    );
    let mut catalogue = f.catalogue();
    catalogue["papers"]["example2023_a_b_random"]["title"] = "Random Features Paper".into();
    fs::write(
        f.root().join("catalogue.yaml"),
        serde_yaml::to_string(&catalogue).unwrap(),
    )
    .unwrap();
    commit_edits(&f.root(), "Draft and example2023_a_b_random");
    // From a clean store, each change is its own commit.
    f.ok(&["mv", "example2023_a_b_random"]);
    let committed = git(&f.root(), &["show", "--name-only", "--format=%s", "HEAD"]);
    assert!(
        committed.starts_with("pegma mv example2023_a_b_random"),
        "{committed}"
    );
    assert_eq!(git(&f.root(), &["status", "--porcelain"]), "");
    // Re-adding with code links it to the existing paper instead of importing it again.
    let out = f.ok(&[
        "add",
        "https://arxiv.org/abs/2305.17310v1",
        "https://github.com/example/random-features",
    ]);
    assert!(out.contains("Already catalogued as example2023_random_features_paper."));
    assert_eq!(
        f.catalogue()["papers"]["example2023_random_features_paper"]["implementations"][0]["repository"],
        "example_random-features"
    );
}

#[test]
fn openreview_papers_and_duplicates_across_sources() {
    let signed_in = [
        ("OPENREVIEW_USERNAME", "me@example.org"),
        ("OPENREVIEW_PASSWORD", "s3cret-pw"),
    ];
    let forum = "https://openreview.net/forum?id=AbC123";
    let f = Fixture::new();
    // A paper from OpenReview alone: the published PDF, its venue and a citation.
    assert!(!f.run(&["add", forum, "--method", "RF"]).status.success());
    let added = f.run_with(&["add", forum, "--method", "RF"], &signed_in);
    let out = String::from_utf8_lossy(&added.stdout);
    assert!(added.status.success(), "{out}");
    assert!(out.contains("Code mentioned by the paper"), "{out}");
    let paper = &f.catalogue()["papers"]["example2024_a_b_random"];
    assert_eq!(paper["sources"]["openreview"], forum);
    assert_eq!(paper["venue"], "ICLR 2024");
    assert_eq!(paper["documents"][0]["venue"], "ICLR 2024");
    assert_eq!(paper["documents"][0]["version"], "ICLR 2024 poster");
    assert!(
        f.root()
            .join(
                "papers/example2024_a_b_random/A & B - Random Features - published - ICLR 2024.pdf"
            )
            .is_file()
    );
    let bib =
        fs::read_to_string(f.root().join("papers/example2024_a_b_random/citation.bib")).unwrap();
    assert!(
        bib.starts_with("@inproceedings{example2024_a_b_random,\n"),
        "{bib}"
    );
    f.ok(&["check"]);
    // The same submission is not added twice; the same paper from arXiv gets
    // its preprint added instead.
    let again = f.run_with(&["add", forum, "--method", "X"], &signed_in);
    assert!(
        String::from_utf8_lossy(&again.stdout)
            .contains("Already catalogued as example2024_a_b_random.")
    );
    let preprint = f.ok(&["add", "https://arxiv.org/abs/2305.17310", "--method", "X"]);
    assert!(
        preprint
            .contains("Already catalogued as example2024_a_b_random (same title and first author)"),
        "{preprint}"
    );
    let example2024_a_b_random = &f.catalogue()["papers"]["example2024_a_b_random"];
    assert_eq!(
        example2024_a_b_random["sources"]["arxiv"],
        "https://arxiv.org/abs/2305.17310"
    );
    assert!(
        example2024_a_b_random["documents"][1]["arxiv"]["id"] == "2305.17310",
        "{example2024_a_b_random:?}"
    );
    assert!(f.catalogue()["papers"]["x"].is_null());

    // The other way round: an OpenReview page of a paper added from arXiv.
    let f = Fixture::new();
    f.ok(&["add", "https://arxiv.org/abs/2305.17310", "--method", "RF"]);
    // Its OpenReview link attaches the published PDF to it instead.
    let out = f.run_with(&["add", forum, "--method", "X"], &signed_in);
    let out = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.contains("Already catalogued as example2023_a_b_random (same title and first author)."),
        "{out}"
    );
    assert!(
        f.root()
            .join("papers/example2023_a_b_random/A & B - {Random} $Features$ - published - ICLR 2024.pdf")
            .is_file()
    );
    assert_eq!(
        f.catalogue()["papers"]["example2023_a_b_random"]["sources"]["openreview"],
        forum
    );
    assert!(f.catalogue()["papers"]["x"].is_null());
    let requests = fs::read_to_string(f.root().join("requests")).unwrap();
    assert!(!requests.contains("s3cret-pw"));
}

#[test]
fn one_add_takes_a_papers_arxiv_openreview_and_code_urls_in_any_order() {
    let signed_in = [
        ("OPENREVIEW_USERNAME", "me@example.org"),
        ("OPENREVIEW_PASSWORD", "s3cret-pw"),
    ];
    let urls = [
        "https://github.com/example/random-features",
        "https://openreview.net/forum?id=AbC123",
        "https://arxiv.org/abs/2305.17310",
    ];
    let f = Fixture::new();
    let args = |extra: &[&'static str]| {
        let mut args = vec!["add"];
        args.extend(urls);
        args.extend(extra);
        args
    };
    let out = f.run_with(&args(&["--method", "RF", "--role", "official"]), &signed_in);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let paper = &f.catalogue()["papers"]["example2023_a_b_random"];
    let paths: Vec<_> = paper["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        paths
            .iter()
            .any(|p| p.contains(" - preprint - arXiv 2305.17310v2.pdf")),
        "{paths:?}"
    );
    assert!(
        paths
            .iter()
            .any(|p| p.ends_with(" - published - ICLR 2024.pdf")),
        "{paths:?}"
    );
    assert_eq!(paper["sources"]["openreview"], urls[1]);
    assert_eq!(
        paper["implementations"][0]["repository"],
        "example_random-features"
    );
    assert_eq!(paper["implementations"][0]["role"], "official");
    let log = git(&f.root(), &["log", "--format=%s"]);
    assert!(log.contains("Add example2023_a_b_random paper"), "{log}");
    assert!(git(&f.root(), &["status", "--porcelain"]).is_empty());
    // Repeating it changes nothing.
    let head = git(&f.root(), &["rev-parse", "HEAD"]);
    let again = f.run_with(&args(&["--method", "RF"]), &signed_in);
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert!(
        String::from_utf8_lossy(&again.stdout)
            .contains("Already catalogued as example2023_a_b_random.")
    );
    assert_eq!(git(&f.root(), &["rev-parse", "HEAD"]), head);
    assert_eq!(f.catalogue()["papers"]["example2023_a_b_random"], *paper);
    // The add moved the citation from arXiv to OpenReview's, keeping the key and eprint.
    let citation =
        || fs::read_to_string(f.root().join("papers/example2023_a_b_random/citation.bib")).unwrap();
    let bib = citation();
    assert!(
        bib.starts_with("@inproceedings{example2023_a_b_random,"),
        "{bib}"
    );
    assert!(bib.contains(
        "booktitle = {The Twelfth International Conference on Learning Representations}"
    ));
    assert!(bib.contains("eprint = {2305.17310}"), "{bib}");
    // bib --upgrade reads OpenReview too, signed in.
    let forum = ["--from", urls[1]];
    let unsigned = f.ok(&[
        "bib",
        "--upgrade",
        "example2023_a_b_random",
        forum[0],
        forum[1],
    ]);
    assert!(unsigned.contains("set OPENREVIEW_USERNAME"), "{unsigned}");
    let upgraded = f.run_with(
        &[
            "bib",
            "--upgrade",
            "example2023_a_b_random",
            forum[0],
            forum[1],
            "--dry-run",
        ],
        &signed_in,
    );
    assert!(
        String::from_utf8_lossy(&upgraded.stdout)
            .contains("@inproceedings from https://openreview.net/forum?id=AbC123"),
        "{}",
        String::from_utf8_lossy(&upgraded.stderr)
    );
    // Two different papers in one add are refused.
    let two = f.run(&[
        "add",
        urls[2],
        "https://arxiv.org/abs/2309.00976",
        "--method",
        "X",
    ]);
    assert!(String::from_utf8_lossy(&two.stderr).contains("add one paper at a time"));
}

#[test]
fn dagstuhl_landing_pages_import_papers_and_dois_attach_published_pdfs() {
    let f = Fixture::new();
    let page = "https://drops.dagstuhl.de/entities/document/10.4230/LIPIcs.ITP.2025.12";
    let doi = "https://doi.org/10.4230/lipics.itp.2025.12";
    let pdf = "https://drops.dagstuhl.de/storage/test/official-paper.pdf";
    let fixture = f.root().join("fixtures/dagstuhl.html");
    let html = include_str!("fixtures/dagstuhl.html");
    fs::write(&fixture, html).unwrap();

    let head = git(&f.root(), &["rev-parse", "HEAD"]);
    let preview = f.ok(&["add", page, "--method", "Patterns", "--dry-run"]);
    assert!(
        preview.contains("example2025_proof_patterns_tactics"),
        "{preview}"
    );
    assert!(!f.root().join("papers").exists());
    assert_eq!(git(&f.root(), &["rev-parse", "HEAD"]), head);

    f.ok(&["add", page, "--method", "Patterns"]);
    let catalogue = f.catalogue();
    let paper = &catalogue["papers"]["example2025_proof_patterns_tactics"];
    assert!(paper["type"].is_null());
    assert_eq!(paper["title"], "Proof Patterns & Tactics");
    assert_eq!(paper["venue"], "ITP 2025");
    assert_eq!(paper["sources"]["published_version"], doi);
    assert_eq!(paper["documents"][0]["source"], pdf);
    assert_eq!(paper["abstract"], "Proof generalization in Lean.");
    let document = f
        .root()
        .join(paper["documents"][0]["path"].as_str().unwrap());
    assert_eq!(fs::read(document).unwrap(), support::pdf());
    assert!(
        f.ok(&["bib", "example2025_proof_patterns_tactics"])
            .starts_with("@inproceedings{example2025_proof_patterns_tactics,")
    );
    assert!(
        f.ok(&["add", doi])
            .contains("Already catalogued as example2025_proof_patterns_tactics")
    );

    let other = Fixture::new();
    fs::write(other.root().join("fixtures/dagstuhl.html"), html).unwrap();
    other.ok(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Preprint",
    ]);
    let attach = other.ok(&["attach", "example2023_a_b_random", doi]);
    assert!(
        attach.contains("Dagstuhl: Proof Patterns & Tactics (ITP 2025)"),
        "{attach}"
    );
    assert_eq!(
        other.catalogue()["papers"]["example2023_a_b_random"]["documents"][1]["source"],
        pdf
    );
    assert!(
        other
            .ok(&["attach", "example2023_a_b_random", page])
            .contains("already attached")
    );
}

#[test]
fn dagstuhl_import_rejects_mismatched_metadata_without_writing() {
    let f = Fixture::new();
    let page = "https://drops.dagstuhl.de/entities/document/10.4230/LIPIcs.ITP.2025.12";
    let html = include_str!("fixtures/dagstuhl.html").replace("ITP.2025.12", "ITP.2025.13");
    fs::write(f.root().join("fixtures/dagstuhl.html"), html).unwrap();
    let before = fs::read(f.root().join("catalogue.yaml")).unwrap();

    let error = f.run(&["add", page]);
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("Publisher DOI does not match"));
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), before);
    assert!(!f.root().join("papers").exists());
    assert!(git(&f.root(), &["status", "--porcelain"]).is_empty());
}

#[test]
fn papers_by_doi_and_published_versions_by_doi() {
    let f = Fixture::new();
    fs::write(
        f.root().join("fixtures/crossref.json"),
        r#"{"message": {"type": "journal-article", "title": ["Kernel <i>Tricks</i> for Tests"],
            "container-title": ["Journal of Tests"], "published": {"date-parts": [[2025, 3]]},
            "author": [{"given": "Jane", "family": "Doe"}],
            "abstract": "<jats:p>We test.</jats:p>",
            "link": [{"URL": "https://example.org/kt.pdf", "content-type": "application/pdf"}]}}"#,
    )
    .unwrap();
    // A published paper with no preprint: Crossref's metadata, the open PDF and
    // the publisher's citation under the catalogue ID.
    f.ok(&["add", "10.1234/kt", "--method", "KT"]);
    let kt = &f.catalogue()["papers"]["doe2025_kernel_tricks_for"];
    assert_eq!(kt["title"], "Kernel Tricks for Tests");
    assert_eq!(kt["venue"], "Journal of Tests 2025");
    assert_eq!(
        kt["sources"]["published_version"],
        "https://doi.org/10.1234/kt"
    );
    assert_eq!(
        kt["documents"][0]["path"],
        "papers/doe2025_kernel_tricks_for/Kernel Tricks for Tests - published - Journal of Tests 2025.pdf"
    );
    let bib = fs::read_to_string(
        f.root()
            .join("papers/doe2025_kernel_tricks_for/citation.bib"),
    )
    .unwrap();
    assert!(
        bib.starts_with("@article{doe2025_kernel_tricks_for,"),
        "{bib}"
    );
    assert!(
        kt["abstract"].as_str().unwrap().contains("We test."),
        "{kt}"
    );
    f.ok(&["check"]);
    let again = f.ok(&["add", "https://doi.org/10.1234/KT", "--method", "X"]);
    assert!(
        again.contains("Already catalogued as doe2025_kernel_tricks_for."),
        "{again}"
    );

    // attach takes a DOI too: Crossref names the open PDF and the venue.
    f.ok(&["add", "https://arxiv.org/abs/2305.17310", "--method", "RF"]);
    let wrong_paper = f.run(&["attach", "example2023_a_b_random", "doi:10.1234/kt"]);
    assert!(
        String::from_utf8_lossy(&wrong_paper.stderr)
            .contains("already belongs to doe2025_kernel_tricks_for")
    );
    let before = f.catalogue();
    let out = f.ok(&["attach", "example2023_a_b_random", "doi:10.1234/other"]);
    assert_eq!(
        before["papers"]["doe2025_kernel_tricks_for"],
        f.catalogue()["papers"]["doe2025_kernel_tricks_for"]
    );
    assert!(
        out.contains("Crossref: Kernel Tricks for Tests (Journal of Tests 2025)"),
        "{out}"
    );
    assert!(out.contains("Warning: the catalogue title is"), "{out}");
    let example2023_a_b_random = &f.catalogue()["papers"]["example2023_a_b_random"];
    // The paper keeps its primary DOI. The attachment records its own DOI.
    assert_eq!(
        example2023_a_b_random["documents"][1]["landing_page"],
        "https://doi.org/10.1234/other"
    );
    assert_eq!(
        example2023_a_b_random["sources"]["published_version"],
        "https://doi.org/10.1234/a_b"
    );
    assert!(
        out.contains("already records https://doi.org/10.1234/a_b"),
        "{out}"
    );
    assert!(
        example2023_a_b_random["documents"][1]["path"]
            .as_str()
            .unwrap()
            .ends_with(" - published - Journal of Tests 2025.pdf")
    );
}

#[test]
fn add_bib_imports_every_identifiable_entry() {
    let f = Fixture::new();
    fs::write(
        f.root().join("fixtures/crossref.json"),
        r#"{"message": {"type": "journal-article", "title": ["Kernel Tricks for Tests"],
            "container-title": ["Journal of Tests"], "published": {"date-parts": [[2025]]},
            "author": [{"given": "Jane", "family": "Doe"}], "link": []}}"#,
    )
    .unwrap();
    let refs = f.dir.path().join("refs.bib");
    fs::write(
        &refs,
        "@article{Doe2023Random, title={A \\& B}, journal={arXiv preprint arXiv:2305.17310}, year={2023}}\n\
         @article{kt_2025, title={Kernel Tricks for Tests}, doi={10.1234/kt}, year={2025}}\n\
         @book{handbook, title={A Handbook}, year={1999}}\n\
         @misc{slides, title={Some Slides}, year={2020}}\n",
    )
    .unwrap();
    let refs = refs.to_str().unwrap();
    let before = fs::read(f.root().join("catalogue.yaml")).unwrap();
    let preview = f.ok(&["add", "--bib", refs, "--dry-run"]);
    assert!(
        preview.contains("== Doe2023Random: https://arxiv.org/abs/2305.17310"),
        "{preview}"
    );
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), before);

    let out = f.ok(&["add", "--bib", refs]);
    assert!(
        out.contains("4 entries: 3 added, 1 skipped, 0 failed"),
        "{out}"
    );
    // A @book needs no identifier; anything else does.
    assert!(
        out.contains(
            "Skipped, with no arXiv ID, DOI, ISBN or OpenReview link, and not a @book: slides"
        ),
        "{out}"
    );
    let c = f.catalogue();
    assert_eq!(
        c["papers"]["example2023_a_b_random"]["sources"]["arxiv"],
        "https://arxiv.org/abs/2305.17310"
    );
    assert_eq!(
        c["papers"]["doe2025_kernel_tricks_for"]["venue"],
        "Journal of Tests 2025"
    );
    assert_eq!(c["papers"]["a_handbook"]["type"], "book");
    assert_eq!(c["papers"]["a_handbook"]["venue"], "1999");
    // Importing it again finds every paper in place.
    let again = f.ok(&["add", "--bib", refs]);
    assert!(
        again.contains("4 entries: 0 added, 1 skipped, 0 failed"),
        "{again}"
    );
    assert!(
        again.contains("Already catalogued as example2023_a_b_random."),
        "{again}"
    );
}

#[test]
fn same_titled_works_are_told_apart_by_identifiers_editions_and_authors() {
    let f = Fixture::new();
    let pdf = f.dir.path().join("book.pdf");
    fs::write(&pdf, support::pdf()).unwrap();
    let pdf = pdf.to_str().unwrap();
    let entry = |key: &str, fields: &str| {
        let path = f.dir.path().join(format!("{key}.bib"));
        fs::write(
            &path,
            format!("@book{{{key}, title={{Reinforcement Learning}}, publisher={{MIT Press}}, {fields}}}"),
        )
        .unwrap();
        path.to_str().unwrap().to_owned()
    };
    let first = entry(
        "sutton1998_reinforcement_learning",
        "author={Sutton, Richard}, edition={1st}, year={1998}",
    );
    f.ok(&["add", &first, pdf]);
    // Another edition is another work, whoever wrote it.
    let second = entry(
        "sutton2018_reinforcement_learning",
        "author={Sutton, Richard}, edition={2nd}, year={2018}",
    );
    let out = f.ok(&["add", &second, pdf]);
    assert!(
        out.contains("sutton1998_reinforcement_learning has the same title but is another work (edition 1, not 2)"),
        "{out}"
    );
    // So is a book by someone else.
    let other = entry("doe", "author={Doe, Jane}, year={2001}");
    let out = f.ok(&["add", &other, pdf]);
    assert!(
        out.contains(
            "sutton1998_reinforcement_learning has the same title but another first author"
        ),
        "{out}"
    );
    assert!(f.catalogue()["papers"]["doe2001_reinforcement_learning"].is_object());
    // Separate works that infer the same ID need distinct methods.
    let third = entry(
        "rl3",
        "author={Sutton, Richard}, edition={3rd}, year={1998}",
    );
    let catalogue = f.root().join("catalogue.yaml");
    let before = fs::read(&catalogue).unwrap();
    let taken = f.run(&["add", &third, pdf]);
    assert!(!taken.status.success());
    assert_eq!(fs::read(&catalogue).unwrap(), before);
    assert!(
        !f.root()
            .join("papers/sutton1998_reinforcement_learning_2")
            .exists()
    );
    assert!(
        String::from_utf8_lossy(&taken.stderr).contains(
            "Inferred paper ID sutton1998_reinforcement_learning is already used by \"Reinforcement Learning\""
        ),
        "{}",
        String::from_utf8_lossy(&taken.stderr)
    );

    let different_method = f.run(&["add", &third, pdf, "--method", "RL Third"]);
    assert!(!different_method.status.success());
    assert!(
        String::from_utf8_lossy(&different_method.stderr)
            .contains("Inferred paper ID sutton1998_reinforcement_learning is already used")
    );

    // With nothing to tell them apart, the user decides; nothing changes until then.
    let bare = entry("bare", "year={1998}");
    let before = fs::read(f.root().join("catalogue.yaml")).unwrap();
    let refused = f.run(&["add", &bare, pdf]);
    let error = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success());
    assert!(
        error.contains(
            "sutton1998_reinforcement_learning has the same title, \"Reinforcement Learning\", and nothing tells them apart"
        ),
        "{error}"
    );
    assert!(
        error.contains("--same-as sutton1998_reinforcement_learning"),
        "{error}"
    );
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), before);
    // --same-as names the work, unless an identifier or edition denies it.
    let denied = f.run(&[
        "add",
        &bare,
        pdf,
        "--same-as",
        "sutton2018_reinforcement_learning",
        "--edition",
        "1st edition",
    ]);
    assert!(
        String::from_utf8_lossy(&denied.stderr)
            .contains("sutton2018_reinforcement_learning is another work (edition 2, not 1)")
    );
    let same = f.ok(&[
        "add",
        &bare,
        "--same-as",
        "sutton1998_reinforcement_learning",
    ]);
    assert!(
        same.contains("Adding to sutton1998_reinforcement_learning, as --same-as says."),
        "{same}"
    );
    assert!(f.catalogue()["papers"]["reinforcement_learning"].is_null());
    f.ok(&["add", &bare, pdf, "--new"]);
    assert!(f.catalogue()["papers"]["reinforcement_learning"].is_object());
    let duplicate = f.ok(&["add", &first]);
    assert!(
        duplicate.contains("Already catalogued as sutton1998_reinforcement_learning"),
        "{duplicate}"
    );
}

#[test]
fn books_by_isbn_or_as_a_pdf_with_their_details() {
    let f = Fixture::new();
    let pdf = f.dir.path().join("book.pdf");
    fs::write(&pdf, support::pdf()).unwrap();
    let pdf = pdf.to_str().unwrap();
    // A PDF alone could be anything; it becomes a book only when asked.
    let refused = f.run(&["add", pdf]);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--book"));

    // An ISBN names the book; Open Library's details, the file as its PDF.
    f.ok(&["add", "isbn:978-0-387-31073-2", pdf]);
    let book = &f.catalogue()["papers"]["bishop2006_pattern_recognition"];
    assert_eq!(book["type"], "book");
    assert_eq!(book["isbn"], "9780387310732");
    assert_eq!(book["title"], "Pattern Recognition");
    assert_eq!(book["venue"], "Springer 2006");
    assert_eq!(
        book["documents"][0]["path"],
        "papers/bishop2006_pattern_recognition/Pattern Recognition - book - Springer 2006.pdf"
    );
    let bib = fs::read_to_string(
        f.root()
            .join("papers/bishop2006_pattern_recognition/citation.bib"),
    )
    .unwrap();
    assert!(
        bib.starts_with("@book{bishop2006_pattern_recognition,"),
        "{bib}"
    );
    assert!(bib.contains("author = {Chris Bishop}"), "{bib}");
    assert!(
        f.ok(&["show", "bishop2006_pattern_recognition"])
            .contains("Book, ISBN 9780387310732")
    );
    let again = f.ok(&["add", "0387310738"]);
    assert!(
        again.contains("Already catalogued as bishop2006_pattern_recognition."),
        "{again}"
    );

    // A PDF with its details given as flags.
    f.ok(&[
        "add",
        pdf,
        "--book",
        "--title",
        "Lecture Notes",
        "--author",
        "Ada Lovelace",
        "--year",
        "2024",
        "--edition",
        "2nd edition",
    ]);
    assert!(
        f.root()
            .join("papers/lovelace2024_lecture_notes/Lecture Notes - book - 2nd edition, 2024.pdf")
            .is_file()
    );
    f.ok(&["check"]);
}

#[test]
fn books_from_a_bib_file_with_a_pdf() {
    let f = Fixture::new();
    let pdf = f.dir.path().join("book.pdf");
    fs::write(&pdf, support::pdf()).unwrap();
    let pdf = pdf.to_str().unwrap();
    let bib = |name: &str, body: &str| {
        let path = f.dir.path().join(name);
        fs::write(&path, body).unwrap();
        path.to_str().unwrap().to_owned()
    };
    // A @book entry is a book; its cite key is the ID and the entry its citation.
    let mackay = bib(
        "mackay.bib",
        "@book{MacKay2003,\n  title = {Information Theory, Inference and Learning Algorithms},\n  author = {MacKay, David J. C.},\n  publisher = {Cambridge University Press},\n  year = {2003},\n  series = {Keep Me}\n}\n",
    );
    let preview = f.ok(&["add", &mackay, pdf, "--dry-run"]);
    assert!(
        preview.contains(
            "David J. C. MacKay\nBook (Cambridge University Press 2003) → papers/mackay2003_information_theory_inference/"
        ),
        "{preview}"
    );
    f.ok(&["add", &mackay, pdf]);
    let book = &f.catalogue()["papers"]["mackay2003_information_theory_inference"];
    assert_eq!(book["type"], "book");
    assert_eq!(
        book["documents"][0]["path"],
        "papers/mackay2003_information_theory_inference/Information Theory, Inference and Learning Algorithms - book - Cambridge University Press 2003.pdf"
    );
    let citation = fs::read_to_string(
        f.root()
            .join("papers/mackay2003_information_theory_inference/citation.bib"),
    )
    .unwrap();
    assert!(citation.starts_with("@book{MacKay2003,\n"), "{citation}");
    assert!(citation.contains("series = {Keep Me}"), "{citation}");
    let again = f.ok(&["add", &mackay]);
    assert!(
        again.contains("Already catalogued as mackay2003_information_theory_inference"),
        "{again}"
    );

    // An ISBN finds Open Library's record; the entry's details correct it.
    let bishop = bib(
        "bishop.bib",
        "@book{bishop, title={Pattern Recognition and Machine Learning}, isbn={978-0-387-31073-2}}",
    );
    f.ok(&["add", &bishop, pdf]);
    let book = &f.catalogue()["papers"]["bishop2006_pattern_recognition_and"];
    assert_eq!(book["title"], "Pattern Recognition and Machine Learning");
    assert_eq!(book["venue"], "Springer 2006");
    assert_eq!(book["isbn"], "9780387310732");

    // Other types: a paper needs an identifier, a chapter is refused, and
    // anything else is a book only when asked.
    let error = |args: &[&str]| String::from_utf8_lossy(&f.run(args).stderr).into_owned();
    let article = bib("article.bib", "@article{a, title={A}, year={2020}}");
    assert!(error(&["add", &article]).contains("which a paper needs"));
    let chapter = bib(
        "chapter.bib",
        "@incollection{ch, title={C}, booktitle={B}, year={2020}}",
    );
    assert!(error(&["add", &chapter, "--book"]).contains("is a chapter"));
    let notes = bib(
        "notes.bib",
        "@techreport{notes, title={Lecture Notes}, institution={MIT}, year={2024}}",
    );
    assert!(error(&["add", &notes, pdf]).contains("pass --book"));
    f.ok(&["add", &notes, pdf, "--book"]);
    assert_eq!(
        f.catalogue()["papers"]["lecture_notes"]["venue"],
        "MIT 2024"
    );
    let two = bib(
        "two.bib",
        "@book{x, title={X}, year={1}}\n@book{y, title={Y}, year={2}}",
    );
    assert!(error(&["add", &two]).contains("--bib"));
    f.ok(&["check"]);
}

#[test]
fn books_by_google_books_url_with_a_pdf() {
    let f = Fixture::new();
    let google = "https://www.google.com/books/edition/Deep_Learning/omivDQAAQBAJ?hl=en";
    // A Google Books URL names a book; the other URL is its PDF.
    let preview = f.ok(&["add", google, "https://example.com/dlbook.pdf", "--dry-run"]);
    assert!(
        preview.contains("Book (MIT Press 2016) → papers/goodfellow2016_deep_learning/Deep Learning - book - MIT Press 2016.pdf (preview)"),
        "{preview}"
    );
    assert!(f.catalogue()["papers"]["goodfellow2016_deep_learning"].is_null());
    f.ok(&["add", google, "https://example.com/dlbook.pdf"]);
    let book = &f.catalogue()["papers"]["goodfellow2016_deep_learning"];
    assert_eq!(book["type"], "book");
    assert_eq!(book["isbn"], "9780262035613");
    assert_eq!(book["venue"], "MIT Press 2016");
    assert_eq!(
        book["sources"]["googlebooks"],
        "https://books.google.com/books?id=omivDQAAQBAJ"
    );
    assert_eq!(
        book["documents"][0]["path"],
        "papers/goodfellow2016_deep_learning/Deep Learning - book - MIT Press 2016.pdf"
    );
    assert_eq!(
        book["documents"][0]["source"],
        "https://example.com/dlbook.pdf"
    );
    let bib = fs::read_to_string(
        f.root()
            .join("papers/goodfellow2016_deep_learning/citation.bib"),
    )
    .unwrap();
    assert!(
        bib.contains("author = {Ian Goodfellow and Yoshua Bengio and Aaron Courville}"),
        "{bib}"
    );
    // Found again by its Google Books URL in another form, or by its ISBN.
    for again in [
        "https://books.google.com/books?id=omivDQAAQBAJ",
        "isbn:9780262035613",
    ] {
        let out = f.ok(&["add", again]);
        assert!(
            out.contains("Already catalogued as goodfellow2016_deep_learning."),
            "{out}"
        );
    }
    let refused = f.run(&["add", google, "https://arxiv.org/abs/2305.17310"]);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Google Books"));
    f.ok(&["check"]);
}

const PMLR_PAGE: &str = "https://proceedings.mlr.press/v306/islam26a.html";
const PMLR_PDF: &str =
    "https://raw.githubusercontent.com/mlresearch/v306/main/assets/islam26a/islam26a.pdf";

fn pmlr_fixture() -> Fixture {
    let f = Fixture::new();
    f.ok(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Example",
    ]);
    fs::write(
        f.root().join("fixtures/pmlr.html"),
        format!("<meta name='citation_pdf_url' content='{PMLR_PDF}'>"),
    )
    .unwrap();
    f
}

#[test]
fn pmlr_external_pdf_preview_attach_repeat_and_direct_pdf() {
    let f = pmlr_fixture();
    let before = fs::read(f.root().join("catalogue.yaml")).unwrap();
    let args = [
        "attach",
        "example2023_a_b_random",
        PMLR_PAGE,
        "--version",
        "ICML 2026",
    ];
    let preview = f.ok(&[
        "attach",
        "example2023_a_b_random",
        PMLR_PAGE,
        "--version",
        "ICML 2026",
        "--dry-run",
    ]);
    assert!(preview.contains(PMLR_PDF), "{preview}");
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), before);
    let requests = fs::read_to_string(f.root().join("requests")).unwrap();
    assert!(requests.contains(PMLR_PAGE));
    assert!(
        !requests.contains(PMLR_PDF),
        "Preview must not download the PDF"
    );
    f.ok(&args);
    let c = f.catalogue();
    assert_eq!(
        c["papers"]["example2023_a_b_random"]["documents"][1]["source"],
        PMLR_PDF
    );
    assert_eq!(
        c["papers"]["example2023_a_b_random"]["sources"]["proceedings"],
        PMLR_PAGE
    );
    assert_eq!(
        c["papers"]["example2023_a_b_random"]["documents"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(f.ok(&args).contains("already attached"));
    // Existing direct PDF URLs never trigger a landing-page lookup.
    fs::remove_file(f.root().join("fixtures/pmlr.html")).unwrap();
    f.ok(&[
        "attach",
        "example2023_a_b_random",
        "https://proceedings.mlr.press/v202/ma23c/ma23c.pdf",
        "--version",
        "ICML 2023",
    ]);
    assert_eq!(
        f.catalogue()["papers"]["example2023_a_b_random"]["documents"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn pmlr_missing_pdf_and_invalid_download_leave_catalogue_and_files_unchanged() {
    let f = pmlr_fixture();
    let before = fs::read(f.root().join("catalogue.yaml")).unwrap();
    let files = fs::read_dir(f.root().join("papers/example2023_a_b_random"))
        .unwrap()
        .count();
    fs::write(
        f.root().join("fixtures/pmlr.html"),
        "<html>Maintenance</html>",
    )
    .unwrap();
    let args = [
        "attach",
        "example2023_a_b_random",
        PMLR_PAGE,
        "--version",
        "ICML 2026",
    ];
    let missing = f.run(&args);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no PDF link"));
    fs::write(
        f.root().join("fixtures/pmlr.html"),
        format!("<a href='{PMLR_PDF}'>Download PDF</a>"),
    )
    .unwrap();
    fs::write(
        f.root().join("fixtures/download.pdf"),
        "<html>Not a PDF</html>",
    )
    .unwrap();
    let invalid = f.run(&args);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("not a PDF"));
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), before);
    assert_eq!(
        fs::read_dir(f.root().join("papers/example2023_a_b_random"))
            .unwrap()
            .count(),
        files
    );
}

#[test]
fn citation_upgrade_retains_preprint_and_supports_selection_preference_and_repeat() {
    let f = Fixture::new();
    f.ok(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Example",
    ]);
    let path = f.root().join("papers/example2023_a_b_random/citation.bib");
    let archive = f
        .root()
        .join("papers/example2023_a_b_random/citation.versions.yaml");
    let preprint = fs::read_to_string(&path).unwrap();
    let before = fs::read(&archive).unwrap();
    let venue = "https://proceedings.neurips.cc/paper_files/paper/2024/hash/0123456789abcdef0123456789abcdef-Abstract-Conference.html";
    let args = [
        "bib",
        "--upgrade",
        "example2023_a_b_random",
        "--from",
        venue,
    ];
    f.ok(&[
        "bib",
        "--upgrade",
        "example2023_a_b_random",
        "--from",
        venue,
        "--dry-run",
    ]);
    assert_eq!(fs::read(&archive).unwrap(), before);
    assert_eq!(fs::read_to_string(&path).unwrap(), preprint);
    f.ok(&args);
    let published = fs::read_to_string(&path).unwrap();
    let history: serde_json::Value =
        serde_yaml::from_str(&fs::read_to_string(&archive).unwrap()).unwrap();
    assert_eq!(history["records"].as_object().unwrap().len(), 2);
    assert_eq!(history["records"]["arxiv-2305.17310v2"]["bib"], preprint);
    assert!(
        history["records"]["arxiv-2305.17310v2"]["documents"][0]
            .as_str()
            .unwrap()
            .ends_with("2305.17310v2")
    );
    let versions = f.ok(&["bib", "--list-versions", "example2023_a_b_random"]);
    assert!(versions.contains("arxiv-2305.17310v2"));
    assert_eq!(f.ok(&["bib", "example2023_a_b_random"]), published);
    let selected = f.ok(&[
        "bib",
        "example2023_a_b_random",
        "--version",
        "arxiv-2305.17310v2",
    ]);
    assert!(selected.starts_with("@misc{example2023_a_b_random-arxiv-2305.17310v2,"));
    assert!(!selected.contains("booktitle"));
    assert!(
        !f.run(&["bib", "--version", "missing", "example2023_a_b_random"])
            .status
            .success()
    );
    // The store committed the upgrade; a hand edit since must not be overwritten.
    fs::write(&path, format!("{published}% my note\n")).unwrap();
    assert!(
        !f.run(&[
            "bib",
            "--prefer",
            "arxiv-2305.17310v2",
            "example2023_a_b_random"
        ])
        .status
        .success(),
        "Dirty preferred citation must not be overwritten"
    );
    fs::write(&path, &published).unwrap();
    let before = fs::read(&archive).unwrap();
    f.ok(&args);
    assert_eq!(
        fs::read(&archive).unwrap(),
        before,
        "Repeat import must not duplicate or rewrite history"
    );
    f.ok(&[
        "bib",
        "--prefer",
        "arxiv-2305.17310v2",
        "--dry-run",
        "example2023_a_b_random",
    ]);
    assert_eq!(fs::read_to_string(&path).unwrap(), published);
    f.ok(&[
        "bib",
        "--prefer",
        "arxiv-2305.17310v2",
        "example2023_a_b_random",
    ]);
    assert!(
        f.ok(&["bib", "example2023_a_b_random"])
            .starts_with("@misc{example2023_a_b_random,")
    );
    assert_eq!(f.catalogue()["papers"].as_object().unwrap().len(), 1);
    f.ok(&["check"]);
}

#[test]
fn combined_import_archives_both_citations_and_invalid_history_is_not_overwritten() {
    let f = Fixture::new();
    let signed = [
        ("OPENREVIEW_USERNAME", "test@example.org"),
        ("OPENREVIEW_PASSWORD", "secret"),
    ];
    let result = f.run_with(
        &[
            "add",
            "https://arxiv.org/abs/2305.17310",
            "https://openreview.net/forum?id=AbC123",
            "--method",
            "Example",
        ],
        &signed,
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let history_path = f
        .root()
        .join("papers/example2023_a_b_random/citation.versions.yaml");
    let history: serde_json::Value =
        serde_yaml::from_str(&fs::read_to_string(&history_path).unwrap()).unwrap();
    assert_eq!(history["records"].as_object().unwrap().len(), 2);
    assert_eq!(history["preferred"], "openreview-abc123");
    fs::write(&history_path, "invalid history").unwrap();
    let old = fs::read(f.root().join("papers/example2023_a_b_random/citation.bib")).unwrap();
    let failed = f.run(&["bib", "--list-versions", "example2023_a_b_random"]);
    assert!(!failed.status.success());
    assert_eq!(
        fs::read(f.root().join("papers/example2023_a_b_random/citation.bib")).unwrap(),
        old
    );
    assert_eq!(
        fs::read_to_string(&history_path).unwrap(),
        "invalid history"
    );
}

#[test]
fn record_can_recover_an_older_preprint_without_changing_the_preferred_citation() {
    let f = Fixture::new();
    f.ok(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Example",
    ]);
    let venue = "https://proceedings.neurips.cc/paper_files/paper/2024/hash/0123456789abcdef0123456789abcdef-Abstract-Conference.html";
    f.ok(&[
        "bib",
        "--upgrade",
        "example2023_a_b_random",
        "--from",
        venue,
    ]);
    // Simulate a legacy collection whose previous upgrade discarded the preprint.
    let archive = f
        .root()
        .join("papers/example2023_a_b_random/citation.versions.yaml");
    fs::remove_file(&archive).unwrap();
    commit_edits(&f.root(), "Legacy published citation");
    let preferred = f.ok(&["bib", "example2023_a_b_random"]);
    let args = [
        "bib",
        "--record",
        "example2023_a_b_random",
        "--from",
        "https://arxiv.org/abs/2305.17310v2",
    ];
    f.ok(&[
        "bib",
        "--record",
        "--dry-run",
        "example2023_a_b_random",
        "--from",
        "https://arxiv.org/abs/2305.17310v2",
    ]);
    assert!(!archive.exists());
    f.ok(&args);
    assert_eq!(f.ok(&["bib", "example2023_a_b_random"]), preferred);
    let history: serde_json::Value =
        serde_yaml::from_str(&fs::read_to_string(&archive).unwrap()).unwrap();
    assert_eq!(history["records"].as_object().unwrap().len(), 2);
    assert!(
        history["records"]["arxiv-2305.17310v2"]["bib"]
            .as_str()
            .unwrap()
            .starts_with("@misc{example2023_a_b_random,")
    );
    commit_edits(&f.root(), "Recovered citation");
    let before = fs::read(&archive).unwrap();
    f.ok(&args);
    assert_eq!(fs::read(&archive).unwrap(), before);
}

#[test]
fn accepted_openreview_submission_without_bibtex_retains_metadata_reference() {
    let f = Fixture::new();
    f.ok(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Example",
    ]);
    let script = f.root().join("bin/curl");
    let body = fs::read_to_string(&script).unwrap().replacen(
        "case \"$url\" in\n",
        "case \"$url\" in\n    */notes\\?id=*) printf '{\"notes\":[{\"content\":{\"title\":\"A & B: Random Features\",\"authors\":[\"Ada\",\"Bo\"],\"venue\":\"TAGML2023 Poster\"}}]}'; exit ;;\n",
        1,
    );
    fs::write(&script, body).unwrap();
    let before = f.ok(&["bib", "example2023_a_b_random"]);
    let result = f.run_with(
        &[
            "bib",
            "--record",
            "example2023_a_b_random",
            "--from",
            "https://openreview.net/forum?id=AbC123",
        ],
        &[
            ("OPENREVIEW_USERNAME", "test@example.org"),
            ("OPENREVIEW_PASSWORD", "secret"),
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("submission metadata"));
    assert_eq!(f.ok(&["bib", "example2023_a_b_random"]), before);
    let history: serde_json::Value = serde_yaml::from_slice(
        &fs::read(
            f.root()
                .join("papers/example2023_a_b_random/citation.versions.yaml"),
        )
        .unwrap(),
    )
    .unwrap();
    let workshop = &history["records"]["openreview-abc123"];
    assert!(
        workshop["bib"]
            .as_str()
            .unwrap()
            .contains("TAGML2023 Poster")
    );
    assert!(workshop["bib"].as_str().unwrap().contains("Ada and Bo"));
    assert_eq!(workshop["source"], "https://openreview.net/forum?id=AbC123");
}

#[test]
fn web_pages_are_recorded_with_their_article() {
    let f = Fixture::new();
    let root = f.root();
    let html = format!(
        r#"<html><head><title>Engines | Notes</title>
        <meta property="og:site_name" content="Notes">
        <meta property="article:published_time" content="2024-02-03T09:00:00Z">
        <meta name="author" content="Ada Lovelace"></head>
        <body><nav>Menu</nav><article><h1>Engines</h1>{}
        <pre><span>x</span> = 1</pre></article></body></html>"#,
        "<p>The analytical engine weaves algebraic patterns, as a loom weaves flowers.</p>"
            .repeat(12)
    );
    fs::write(root.join("fixtures/page.html"), html).unwrap();
    // A headless browser renders the page, in a profile of its own.
    let browser = root.join("bin/chromium");
    fs::write(
        &browser,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"$PEGMA_TEST_ROOT/browser\"\ncat \"$PEGMA_TEST_ROOT/fixtures/page.html\"\n",
    )
    .unwrap();
    fs::set_permissions(&browser, fs::Permissions::from_mode(0o755)).unwrap();
    // Tests otherwise run without a browser; this one finds the fake by name.
    let browse = |args: &[&str]| {
        let output = f.run_with(args, &[("PEGMA_BROWSER", "chromium")]);
        let out = String::from_utf8_lossy(&output.stdout).into_owned();
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{out}{err}");
        out
    };
    // A URL alone that names no paper, book or code is a web page.
    let out = browse(&[
        "add",
        "https://blog.example.org/engines/?utm_source=feed#top",
    ]);
    assert!(out.contains("Adding as a web page."), "{out}");
    assert!(out.contains("Added lovelace2024_engines."), "{out}");
    let rendered = fs::read_to_string(root.join("browser")).unwrap();
    assert!(rendered.contains("--headless"), "{rendered}");
    assert!(rendered.contains("--user-data-dir="), "{rendered}");
    let c = f.catalogue();
    let page = &c["papers"]["lovelace2024_engines"];
    assert_eq!(page["type"], "web");
    assert_eq!(page["sources"]["web"], "https://blog.example.org/engines");
    assert_eq!(page["site"], "Notes");
    assert_eq!(page["published"], "2024-02-03");
    assert!(page["accessed"].is_string());
    assert_eq!(
        page["documents"][0]["path"],
        "papers/lovelace2024_engines/page.md"
    );
    let saved = fs::read_to_string(root.join("papers/lovelace2024_engines/page.md")).unwrap();
    assert!(
        saved
            .starts_with("# Engines\n\nSaved by Pegma from <https://blog.example.org/engines> on "),
        "{saved}"
    );
    assert!(saved.contains("```\nx = 1\n```"), "{saved}");
    let citation =
        fs::read_to_string(root.join("papers/lovelace2024_engines/citation.bib")).unwrap();
    assert!(
        citation.starts_with("@online{lovelace2024_engines,"),
        "{citation}"
    );
    assert!(citation.contains("author = {Ada Lovelace}"), "{citation}");
    // Another form of its URL is the same page.
    assert!(
        browse(&["add", "http://blog.example.org/engines", "--web"])
            .contains("Already catalogued as lovelace2024_engines")
    );
    // Its article is searched, and show and status know it as a web page.
    assert!(
        f.ok(&["grep", "algebraic patterns"])
            .contains("papers/lovelace2024_engines/page.md:"),
        "grep"
    );
    let shown = f.ok(&["show", "lovelace2024_engines"]);
    assert!(shown.contains("Web page, Notes"), "{shown}");
    assert!(shown.contains("Published: 2024-02-03"), "{shown}");
    assert!(!f.ok(&["status", "--offline"]).contains("without a PDF"));
    f.ok(&["check", "--strict"]);
    let html = fs::read_to_string(root.join("fixtures/page.html")).unwrap();
    fs::write(
        root.join("fixtures/page.html"),
        html.replace("Engines | Notes", "Other | Notes"),
    )
    .unwrap();
    // Without a browser, curl fetches it; --no-save keeps the citation alone.
    let output = f.run_with(
        &[
            "add",
            "https://blog.example.org/other",
            "--web",
            "--no-save",
            "--method",
            "Other",
        ],
        &[("PEGMA_BROWSER", "none")],
    );
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{out}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(out.contains("with curl"), "{out}");
    assert_eq!(
        f.catalogue()["papers"]["lovelace2024_other"]["documents"],
        serde_json::json!([])
    );
    assert!(!root.join("papers/lovelace2024_other/page.md").exists());
    // An ID from the title takes its first three words, after the author and year.
    let html = fs::read_to_string(root.join("fixtures/page.html")).unwrap();
    fs::write(
        root.join("fixtures/page.html"),
        html.replace("Other | Notes", "The Theory of the Engines | Notes"),
    )
    .unwrap();
    assert!(
        browse(&["add", "https://blog.example.org/theory", "--web"])
            .contains("Added lovelace2024_the_theory_of.")
    );
}

#[test]
fn update_openreview_compares_pdf_bytes_and_keeps_the_catalogue_identity() {
    let f = Fixture::new();
    let env = [
        ("OPENREVIEW_USERNAME", "test@example.invalid"),
        ("OPENREVIEW_PASSWORD", "test-password"),
    ];
    let root = f.root();
    let added = f.run_with(
        &["add", "https://openreview.net/forum?id=revisionTest"],
        &env,
    );
    assert!(added.status.success(), "{added:?}");
    let catalogue = f.catalogue();
    let (key, paper) = catalogue["papers"]
        .as_object()
        .unwrap()
        .iter()
        .next()
        .unwrap();
    let relative = paper["documents"][0]["path"].as_str().unwrap();
    let original = fs::read(root.join(relative)).unwrap();
    let head = git(&root, &["rev-parse", "HEAD"]);
    let notes = |attachment: &str| {
        fs::write(
            root.join("fixtures/openreview-notes.json"),
            serde_json::to_vec(&serde_json::json!({
                "notes": [{
                    "id": "revisionTest",
                    "content": {
                        "venue": {"value": "ICLR 2024 poster"},
                        "pdf": {"value": attachment},
                    }
                }]
            }))
            .unwrap(),
        )
        .unwrap();
    };
    notes("/pdf/firstHash.pdf");
    let preview = f.run_with(&["update-papers", "--dry-run", key], &env);
    assert!(preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout).contains("needs verification"));
    let requests = || fs::read_to_string(root.join("requests")).unwrap();
    assert!(!requests().contains("/pdf/firstHash.pdf"));
    assert!(
        f.ok(&["outdated", key])
            .contains("OpenReview PDF needs verification")
    );
    let compare = f.run_with(&["update", "--papers", "--available", key], &env);
    assert!(compare.status.success(), "{compare:?}");
    assert!(String::from_utf8_lossy(&compare.stdout).contains("is unchanged"));
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert!(
        !f.ok(&["outdated", key])
            .contains("OpenReview PDF needs verification")
    );
    let after_first_compare = requests();
    assert!(after_first_compare.contains("/pdf/firstHash.pdf"));
    let repeat = f.run_with(&["update-papers", key], &env);
    assert!(repeat.status.success(), "{repeat:?}");
    assert_eq!(requests(), after_first_compare);

    let cache_file = root.join(".git/pegma/paper-updates.json");
    let mut cache: serde_json::Value =
        serde_json::from_slice(&fs::read(&cache_file).unwrap()).unwrap();
    cache["openreview"]["observations"]["revisionTest"]["checked_at"] = 0.into();
    fs::write(&cache_file, serde_json::to_vec(&cache).unwrap()).unwrap();
    notes("/pdf/secondHash.pdf");
    let mut newer = original.clone();
    newer.extend(b"\n% revised OpenReview PDF\n");
    fs::write(root.join("fixtures/download.pdf"), &newer).unwrap();
    let update = f.run_with(&["update-papers", key], &env);
    assert!(update.status.success(), "{update:?}");
    assert_ne!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read(root.join(relative)).unwrap(), newer);
    let after = f.catalogue();
    assert_eq!(
        after["papers"][key]["documents"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        after["papers"][key]["documents"][0]["openreview"]["revision"],
        "/pdf/secondHash.pdf"
    );
}

#[test]
fn deep_sets_can_be_added_then_attach_its_proceedings_and_code() {
    let f = Fixture::new();
    let root = f.root();
    let feed = r#"<feed xmlns="http://www.w3.org/2005/Atom" xmlns:arxiv="http://arxiv.org/schemas/atom"><entry>
<id>https://arxiv.org/abs/1703.06114v2</id><title>Deep Sets</title>
<summary>Permutation invariant functions.</summary><author><name>Manzil Zaheer</name></author>
<published>2017-03-17T00:00:00Z</published><updated>2017-04-01T00:00:00Z</updated>
<arxiv:primary_category term="cs.LG"/><category term="cs.LG"/>
</entry></feed>"#;
    fs::write(root.join("fixtures/feed.xml"), feed).unwrap();
    let local_upstream = f.dir.path().join("upstream");
    let redirect = format!("url.{}.insteadOf", local_upstream.display());
    git(
        &root,
        &[
            "config",
            "--add",
            &redirect,
            "https://github.com/manzilzaheer/DeepSets.git",
        ],
    );
    let preprint = "https://arxiv.org/abs/1703.06114";
    let proceedings = "https://proceedings.neurips.cc/paper_files/paper/2017/hash/f22e4747da1aa27e363d86d40ff442fe-Abstract.html";
    let code = "https://github.com/manzilzaheer/DeepSets";
    let key = "zaheer2017_deep_sets";
    f.ok(&["add", "--method", "DeepSets", preprint]);
    f.ok(&["attach", key, proceedings]);
    f.ok(&["attach", key, code, "--role", "official"]);
    let catalogue = f.catalogue();
    let paper = &catalogue["papers"][key];
    assert_eq!(paper["methods"], serde_json::json!(["DeepSets"]));
    assert_eq!(paper["documents"].as_array().unwrap().len(), 2);
    assert_eq!(paper["documents"][1]["landing_page"], proceedings);
    assert_eq!(
        paper["implementations"][0]["repository"],
        "manzilzaheer_deepsets"
    );
    assert_eq!(paper["implementations"][0]["role"], "official");
    let head = git(&root, &["rev-parse", "HEAD"]);
    let requests = fs::read(root.join("requests")).unwrap();
    f.ok(&["attach", key, preprint]);
    f.ok(&["attach", key, proceedings]);
    f.ok(&["attach", key, code]);
    assert!(
        !f.run(&["attach", key, code, "--version", "NeurIPS 2017"])
            .status
            .success()
    );
    assert!(
        !f.run(&["attach", key, preprint, "--role", "official"])
            .status
            .success()
    );
    let conflict = f.run(&[
        "attach",
        key,
        "https://example.org/different.pdf",
        "--version",
        "NeurIPS 2017",
    ]);
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("Choose a distinct --version"));
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read(root.join("requests")).unwrap(), requests);
    assert_eq!(f.catalogue(), catalogue);

    // An existing published copy does not suppress a distinct source passed to add.
    let env = [
        ("OPENREVIEW_USERNAME", "me@example.org"),
        ("OPENREVIEW_PASSWORD", "test"),
    ];
    let forum = "https://openreview.net/forum?id=secondEdition";
    let output = f.run_with(&["add", "--same-as", key, forum], &env);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        f.catalogue()["papers"][key]["documents"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let head = git(&root, &["rev-parse", "HEAD"]);
    f.ok(&["attach", key, "https://openreview.net/pdf?id=secondEdition"]);
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert!(!f.run(&["add", "--paper", key, code]).status.success());
}

#[test]
fn attach_arxiv_preserves_the_existing_published_copy_and_citation() {
    let f = Fixture::new();
    let forum = "https://openreview.net/forum?id=initialPublication";
    let env = [
        ("OPENREVIEW_USERNAME", "me@example.org"),
        ("OPENREVIEW_PASSWORD", "test"),
    ];
    let output = f.run_with(&["add", forum], &env);
    assert!(output.status.success(), "{output:?}");
    let before = f.catalogue();
    let (id, paper) = before["papers"].as_object().unwrap().iter().next().unwrap();
    let citation = f.root().join(paper["citation"].as_str().unwrap());
    let saved_citation = fs::read(&citation).unwrap();
    f.ok(&["attach", id, "https://arxiv.org/abs/2305.17310v2"]);
    let after = f.catalogue();
    let paper = &after["papers"][id];
    assert_eq!(
        paper["sources"]["arxiv"],
        "https://arxiv.org/abs/2305.17310"
    );
    assert_eq!(paper["documents"].as_array().unwrap().len(), 2);
    assert_eq!(paper["documents"][1]["arxiv"]["version"], 2);
    assert_eq!(fs::read(&citation).unwrap(), saved_citation);
}

#[test]
fn add_combines_a_preprint_proceedings_and_code_in_one_entry() {
    let f = Fixture::new();
    let proceedings = "https://proceedings.neurips.cc/paper_files/paper/2017/hash/f22e4747da1aa27e363d86d40ff442fe-Abstract.html";
    f.ok(&[
        "add",
        proceedings,
        "https://arxiv.org/abs/2305.17310",
        "https://github.com/example/random-features",
    ]);
    let catalogue = f.catalogue();
    assert_eq!(catalogue["papers"].as_object().unwrap().len(), 1);
    let paper = &catalogue["papers"]["example2023_a_b_random"];
    assert_eq!(paper["documents"].as_array().unwrap().len(), 2);
    assert_eq!(paper["documents"][1]["landing_page"], proceedings);
    assert_eq!(
        paper["implementations"][0]["repository"],
        "example_random-features"
    );
}
