#![allow(clippy::unwrap_used, reason = "a test fails on the panic")]
#![cfg(unix)]
#[path = "support/git.rs"]
mod git;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};

/// A page as LaTeXML makes it for arXiv.
const HTML: &str = r#"<html><body><article class="ltx_document"><h1 class="ltx_title ltx_title_document">Random Features</h1>
<section id="S1" class="ltx_section"><h2 class="ltx_title ltx_title_section"><span class="ltx_tag ltx_tag_section">1 </span>Introduction</h2>
<p>A constant key <math alttext="k_{j}" display="inline"><mi>k</mi></math>.</p></section>
<section id="S2" class="ltx_section"><h2 class="ltx_title ltx_title_section"><span class="ltx_tag ltx_tag_section">2 </span>Method</h2>
<p>Random features.</p></section></article></body></html>"#;

struct Fixture {
    dir: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git::init(root);
        fs::write(
            root.join("catalogue.yaml"),
            "{repositories: {}, papers: {}, custom: {keep: true}}\n",
        )
        .unwrap();
        fs::write(root.join("uncommitted-notes.txt"), "keep my edits").unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        fs::write(root.join("feed.xml"), include_str!("fixtures/arxiv.xml")).unwrap();
        fs::write(root.join("download.pdf"), pdf()).unwrap();
        let mut archive = tar::Builder::new(Vec::new());
        let body = b"\\documentclass{article}\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive
            .append_data(&mut header, "main.tex", &body[..])
            .unwrap();
        let tar = archive.into_inner().unwrap();
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        use std::io::Write;
        gzip.write_all(&tar).unwrap();
        fs::write(root.join("download.src"), gzip.finish().unwrap()).unwrap();
        fs::write(root.join("download.html"), HTML).unwrap();
        let script = root.join("bin/curl");
        fs::write(
            &script,
            r#"#!/bin/sh
printf 'request\n' >> "$PEGMA_TEST_ROOT/requests"
out=''
url=''
headers=''
while [ "$#" -gt 0 ]; do
    if [ "$1" = --output ]; then
        out="$2"
        shift
    elif [ "$1" = --dump-header ]; then
        headers="$2"
        shift
    elif [ "${1#https://}" != "$1" ]; then
        url="$1"
    fi
    shift
done
case "$url" in
    */api/query*) if [ -n "$headers" ] && [ -f "$PEGMA_TEST_ROOT/ratelimit" ]; then
        printf 'HTTP/2 429\r\nRetry-After: 1800\r\n\r\n' > "$headers"
        exit 22
    fi ;;
    */src/*) if [ -f "$PEGMA_TEST_ROOT/download.src" ]; then cp "$PEGMA_TEST_ROOT/download.src" "$out"; printf '200'; else printf '404'; fi; exit ;;
    */html/*) if [ -f "$PEGMA_TEST_ROOT/download.html" ]; then cp "$PEGMA_TEST_ROOT/download.html" "$out"; printf '200'; else printf '404'; fi; exit ;;
esac
if [ -n "$out" ]; then
    cp "$PEGMA_TEST_ROOT/download.pdf" "$out"
    exit
fi
cat "$PEGMA_TEST_ROOT/feed.xml"
"#,
        )
        .unwrap();
        fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir }
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn run(&self, args: &[&str]) -> Output {
        let mut paths = vec![self.root().join("bin")];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        Command::new(env!("CARGO_BIN_EXE_pegma"))
            .env("PEGMA_BROWSER", "none")
            .arg("-C")
            .arg(self.root())
            .args(args)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("PEGMA_TEST_ROOT", self.root())
            .env("XDG_CACHE_HOME", self.root().join(".git/test-cache"))
            .env("XDG_CONFIG_HOME", self.root().join(".git/test-config"))
            .output()
            .unwrap()
    }
    fn requests(&self) -> usize {
        fs::read_to_string(self.root().join("requests"))
            .unwrap_or_default()
            .lines()
            .count()
    }
}
mod support;
use support::pdf;

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn cli_preview_import_duplicate_and_picker() {
    let f = Fixture::new();
    let original = fs::read(f.root().join("catalogue.yaml")).unwrap();
    // The title determines the ID with or without a method.
    let unnamed = f.run(&["add", "https://arxiv.org/abs/2305.17310", "--dry-run"]);
    success(&unnamed);
    let unnamed = String::from_utf8_lossy(&unnamed.stdout);
    assert!(
        unnamed.contains("→ papers/example2023_a_b_random/")
            && !unnamed.contains("is a provisional ID"),
        "{unnamed}"
    );
    let preview = f.run(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "RF+",
        "--dry-run",
    ]);
    success(&preview);
    assert!(String::from_utf8_lossy(&preview.stdout).contains("→ papers/example2023_a_b_random/"));
    // Each preview read the feed alone.
    assert_eq!(f.requests(), 2);
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), original);
    assert!(!f.root().join("papers").exists());
    success(&f.run(&[
        "add",
        "https://arxiv.org/pdf/2305.17310v2.pdf",
        "--method",
        "Example",
        "--method",
        " example ",
    ]));
    // The feed, the PDF, the TeX source and the HTML.
    assert_eq!(f.requests(), 6);
    let imported: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(f.root().join("catalogue.yaml")).unwrap()).unwrap();
    assert_eq!(
        imported["papers"]["example2023_a_b_random"]["methods"],
        serde_yaml::from_str::<serde_yaml::Value>("[Example]").unwrap()
    );
    let source = &imported["papers"]["example2023_a_b_random"]["documents"][0]["tex_source"];
    assert_eq!(source["url"], "https://arxiv.org/src/2305.17310v2");
    assert!(
        f.root()
            .join(source["path"].as_str().unwrap())
            .join("main.tex")
            .is_file()
    );
    let html = &imported["papers"]["example2023_a_b_random"]["documents"][0]["html"];
    assert_eq!(html["url"], "https://arxiv.org/html/2305.17310v2");
    let markdown = fs::read_to_string(f.root().join(html["path"].as_str().unwrap())).unwrap();
    assert!(markdown.contains("## 1 Introduction {#S1}"), "{markdown}");
    assert!(markdown.contains("A constant key $k_{j}$."), "{markdown}");
    success(&f.run(&["check", "--strict"]));
    let shown = f.run(&["show", "example2023_a_b_random", "--json", "--relative"]);
    success(&shown);
    let shown: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    let directory = source["path"].as_str().unwrap();
    assert_eq!(shown["pdfs"][0]["tex"]["directory"], directory);
    assert_eq!(
        shown["pdfs"][0]["tex"]["main"],
        format!("{directory}/main.tex")
    );
    let full = f.run(&["show", "example2023_a_b_random", "--full"]);
    success(&full);
    let full = String::from_utf8(full.stdout).unwrap();
    assert!(
        full.contains(
            &f.root()
                .join(directory)
                .join("main.tex")
                .display()
                .to_string()
        )
    );
    assert!(full.contains("https://arxiv.org/html/2305.17310v2"));
    assert!(!full.contains("unverified"));
    assert!(
        shown["additional_urls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["url"].as_str() == html["url"].as_str())
    );
    let tex = f.run(&["paths", "example2023_a_b_random", "--tex", "--relative"]);
    success(&tex);
    assert_eq!(
        String::from_utf8(tex.stdout).unwrap(),
        format!("{directory}\n")
    );
    assert_eq!(
        shown["pdfs"][0]["html"],
        serde_json::json!({"url": "https://arxiv.org/html/2305.17310v2",
            "path": "papers/example2023_a_b_random/html/arxiv-2305.17310v2.md"})
    );
    let html = f.run(&["links", "example2023_a_b_random", "--html"]);
    success(&html);
    assert_eq!(html.stdout, b"https://arxiv.org/html/2305.17310v2\n");
    let method = f.run(&[
        "links",
        "example2023_a_b_random",
        "--html",
        "--section",
        "meth",
    ]);
    success(&method);
    assert_eq!(method.stdout, b"https://arxiv.org/html/2305.17310v2#S2\n");
    let missing = f.run(&[
        "links",
        "example2023_a_b_random",
        "--html",
        "--section",
        "results",
    ]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("No section of example2023_a_b_random")
    );
    // `text` reads the HTML first, or the TeX, by section or as an outline.
    let read = f.run(&["text", "example2023_a_b_random", "--section", "method"]);
    success(&read);
    assert_eq!(read.stdout, b"## 2 Method {#S2}\n\nRandom features.\n");
    let outline: serde_json::Value = serde_json::from_slice(
        &f.run(&["text", "example2023_a_b_random", "--outline", "--json"])
            .stdout,
    )
    .unwrap();
    assert_eq!(outline["kind"], "html");
    assert!(outline["text"].is_null());
    assert_eq!(outline["outline"][1]["label"], "1 Introduction");
    assert_eq!(outline["outline"][1]["anchor"], "S1");
    let section: serde_json::Value = serde_json::from_slice(
        &f.run(&["text", "example2023_a_b_random", "--section", "1", "--json"])
            .stdout,
    )
    .unwrap();
    assert_eq!(section["web"], "https://arxiv.org/html/2305.17310v2#S1");
    let tex = f.run(&["text", "example2023_a_b_random", "--tex"]);
    success(&tex);
    assert_eq!(tex.stdout, b"% main.tex:1\n\\documentclass{article}\n");
    let pages = f.run(&["text", "example2023_a_b_random", "--html", "--page", "2"]);
    assert!(String::from_utf8_lossy(&pages.stderr).contains("Pages are a PDF's"));
    let found = f.run(&["grep", "--text", "constant key"]);
    success(&found);
    assert_eq!(
        found.stdout,
        b"papers/example2023_a_b_random/html/arxiv-2305.17310v2.md:5:A constant key $k_{j}$.\n"
    );
    let pick = f.run(&["paths", "example2023_a_b_random", "--pdf", "--relative"]);
    success(&pick);
    assert_eq!(
        String::from_utf8(pick.stdout).unwrap(),
        "papers/example2023_a_b_random/A & B - {Random} $Features$ - preprint - arXiv 2305.17310v2.pdf\n"
    );
    let catalogue = fs::read(f.root().join("catalogue.yaml")).unwrap();
    let duplicate = f.run(&[
        "add",
        "https://arxiv.org/html/2305.17310v1",
        "--method",
        "Different",
    ]);
    success(&duplicate);
    assert!(
        String::from_utf8_lossy(&duplicate.stdout)
            .contains("Already catalogued as example2023_a_b_random")
    );
    assert_eq!(f.requests(), 6);
    assert_eq!(
        fs::read(f.root().join("catalogue.yaml")).unwrap(),
        catalogue
    );
    assert!(!f.root().join("papers/different").exists());
    assert_eq!(
        fs::read_to_string(f.root().join("uncommitted-notes.txt")).unwrap(),
        "keep my edits"
    );
    // A rename moves the HTML's Markdown with the paper.
    let path = f.root().join("catalogue.yaml");
    let mut changed: serde_yaml::Value = serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    changed["papers"]["example2023_a_b_random"]["title"] = "Renamed".into();
    fs::write(path, serde_yaml::to_string(&changed).unwrap()).unwrap();
    git::commit_fixture(f.root());
    success(&f.run(&["mv", "example2023_a_b_random"]));
    success(&f.run(&["check", "--strict"]));
    let moved: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(f.root().join("catalogue.yaml")).unwrap()).unwrap();
    assert_eq!(
        moved["papers"]["example2023_renamed"]["documents"][0]["html"]["path"],
        "papers/example2023_renamed/html/arxiv-2305.17310v2.md"
    );
    assert!(
        f.root()
            .join("papers/example2023_renamed/html/arxiv-2305.17310v2.md")
            .is_file()
    );
}
#[test]
fn cli_rejects_bad_pdf_and_concurrent_writer_without_catalogue_change() {
    let f = Fixture::new();
    let original = fs::read(f.root().join("catalogue.yaml")).unwrap();
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(f.root().join(".git/pegma.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let blocked = f.run(&["add", "https://arxiv.org/abs/2305.17310"]);
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("Another Pegma update"));
    assert_eq!(f.requests(), 0);
    drop(lock);
    fs::write(f.root().join("download.pdf"), "%PDF-fake, not parseable").unwrap();
    let invalid = f.run(&["add", "https://arxiv.org/abs/2305.17310"]);
    assert!(!invalid.status.success());
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), original);
    assert_eq!(fs::read_dir(f.root().join("papers")).unwrap().count(), 0);
}

#[test]
fn url_dispatch_rejects_inapplicable_options_and_ambiguous_urls_before_network() {
    let f = Fixture::new();
    for args in [
        vec![
            "add",
            "https://github.com/owner/repo",
            "--method",
            "Example",
            "--dry-run",
        ],
        vec![
            "attach",
            "missing",
            "https://arxiv.org/abs/2305.17310",
            "--role",
            "official",
            "--dry-run",
        ],
        vec![
            "add",
            "https://github.com/owner/repo/tree/main",
            "--dry-run",
        ],
        // A paper site's URL that names no paper is refused, not added as a page.
        vec!["add", "https://arxiv.org/abs/not-an-id", "--dry-run"],
        vec![
            "add",
            "https://example.org/paper",
            "--date",
            "2024",
            "--dry-run",
        ],
        vec![
            "add",
            "https://github.com/owner/repo",
            "--role",
            "official",
            "--dry-run",
        ],
        vec![
            "attach",
            "missing",
            "https://github.com/owner/repo",
            "--dry-run",
        ],
    ] {
        let result = f.run(&args);
        assert!(!result.status.success(), "{args:?}");
    }
    assert_eq!(f.requests(), 0);
    assert!(!f.root().join("code").exists());
}

#[test]
fn update_uses_structured_revision_current_title_and_preserves_published_copy() {
    let f = Fixture::new();
    success(&f.run(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Example",
    ]));
    let mut catalogue: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(f.root().join("catalogue.yaml")).unwrap()).unwrap();
    let paper = &mut catalogue["papers"]["example2023_a_b_random"];
    let old = paper["documents"][0]["path"].as_str().unwrap().to_owned();
    assert_eq!(paper["documents"][0]["arxiv"]["version"], 2);
    paper["title"] = "Corrected Title".into();
    paper["documents"][0]["version"] = "Archived revision".into();
    paper["documents"].as_sequence_mut().unwrap().push(
        serde_yaml::from_str(
            "{path: papers/example2023_a_b_random/published.pdf, version: published}",
        )
        .unwrap(),
    );
    fs::write(
        f.root().join("papers/example2023_a_b_random/published.pdf"),
        b"publisher bytes",
    )
    .unwrap();
    fs::write(
        f.root().join("catalogue.yaml"),
        serde_yaml::to_string(&catalogue).unwrap(),
    )
    .unwrap();
    fs::write(
        f.root().join("feed.xml"),
        include_str!("fixtures/arxiv.xml").replace("2305.17310v2", "2305.17310v3"),
    )
    .unwrap();
    git::commit_fixture(f.root());
    success(&f.run(&["update-papers", "example2023_a_b_random"]));
    success(&f.run(&["check"]));
    let history: serde_json::Value = serde_yaml::from_slice(
        &fs::read(
            f.root()
                .join("papers/example2023_a_b_random/citation.versions.yaml"),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(history["records"]["arxiv-2305.17310v2"].is_object());
    assert!(history["records"]["arxiv-2305.17310v3"].is_object());
    assert_eq!(history["preferred"], "arxiv-2305.17310v2");
    let c: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(f.root().join("catalogue.yaml")).unwrap()).unwrap();
    let docs = c["papers"]["example2023_a_b_random"]["documents"]
        .as_sequence()
        .unwrap();
    assert_eq!(docs.len(), 2);
    assert_eq!(
        docs[1]["path"],
        "papers/example2023_a_b_random/Corrected Title - preprint - arXiv 2305.17310v3.pdf"
    );
    assert_eq!(docs[1]["arxiv"]["version"], 3);
    assert!(
        !f.root()
            .join("papers/example2023_a_b_random/source/arxiv-2305.17310v2")
            .exists()
    );
    assert!(
        f.root()
            .join(docs[1]["tex_source"]["path"].as_str().unwrap())
            .join("main.tex")
            .is_file()
    );
    assert!(!f.root().join(old).exists());
    // The new revision's HTML replaces the old one's with it.
    assert_eq!(
        docs[1]["html"]["url"],
        "https://arxiv.org/html/2305.17310v3"
    );
    assert!(
        f.root()
            .join(docs[1]["html"]["path"].as_str().unwrap())
            .is_file()
    );
    assert!(
        !f.root()
            .join("papers/example2023_a_b_random/html/arxiv-2305.17310v2.md")
            .exists()
    );
    assert_eq!(
        fs::read(f.root().join(docs[1]["path"].as_str().unwrap())).unwrap(),
        pdf()
    );
    assert_eq!(
        fs::read(f.root().join("papers/example2023_a_b_random/published.pdf")).unwrap(),
        b"publisher bytes"
    );
}

#[test]
fn backfills_missing_source_and_accepts_pdf_only_submissions() {
    let f = Fixture::new();
    fs::remove_file(f.root().join("download.src")).unwrap();
    success(&f.run(&[
        "add",
        "https://arxiv.org/abs/2305.17310",
        "--method",
        "Example",
    ]));
    let catalogue: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(f.root().join("catalogue.yaml")).unwrap()).unwrap();
    assert!(catalogue["papers"]["example2023_a_b_random"]["documents"][0]["tex_source"].is_null());
    fs::write(f.root().join("download.src"), {
        let mut archive = tar::Builder::new(Vec::new());
        let body = b"\\documentclass{article}\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive
            .append_data(&mut header, "main.tex", &body[..])
            .unwrap();
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        use std::io::Write;
        gzip.write_all(&archive.into_inner().unwrap()).unwrap();
        gzip.finish().unwrap()
    })
    .unwrap();
    assert!(f.root().join("uncommitted-notes.txt").exists());
    // arXiv has not converted it yet: the source comes, and the HTML is asked again later.
    fs::rename(f.root().join("download.html"), f.root().join("later.html")).unwrap();
    let first = f.run(&["sources", "example2023_a_b_random"]);
    success(&first);
    assert!(String::from_utf8_lossy(&first.stdout).contains("arXiv has no HTML for 2305.17310v2"));
    success(&f.run(&["check"]));
    let updated: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(f.root().join("catalogue.yaml")).unwrap()).unwrap();
    let source = &updated["papers"]["example2023_a_b_random"]["documents"][0]["tex_source"];
    assert!(
        f.root()
            .join(source["path"].as_str().unwrap())
            .join("main.tex")
            .is_file()
    );
    assert!(updated["papers"]["example2023_a_b_random"]["documents"][0]["html"].is_null());
    fs::rename(f.root().join("later.html"), f.root().join("download.html")).unwrap();
    let preview = f.run(&["sources", "example2023_a_b_random", "--dry-run"]);
    success(&preview);
    assert!(String::from_utf8_lossy(&preview.stdout).contains(
        "2305.17310v2 HTML -> papers/example2023_a_b_random/html/arxiv-2305.17310v2.md (preview)"
    ));
    success(&f.run(&["sources", "example2023_a_b_random"]));
    success(&f.run(&["check", "--strict"]));
    let updated: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(f.root().join("catalogue.yaml")).unwrap()).unwrap();
    assert_eq!(
        updated["papers"]["example2023_a_b_random"]["documents"][0]["html"]["path"],
        "papers/example2023_a_b_random/html/arxiv-2305.17310v2.md"
    );
    assert!(
        f.root()
            .join("papers/example2023_a_b_random/html/arxiv-2305.17310v2.md")
            .is_file()
    );
}

#[test]
fn incomplete_metadata_yields_a_provisional_title_id() {
    let f = Fixture::new();
    let pdf = f.root().join("handbook.pdf");
    fs::write(&pdf, support::pdf()).unwrap();
    let added = f.run(&[
        "add",
        pdf.to_str().unwrap(),
        "--book",
        "--title",
        "Random Features",
        "--publisher",
        "Test Press",
    ]);
    success(&added);
    assert!(String::from_utf8_lossy(&added.stdout).contains("random_features is a provisional ID"));
    let ids = f.run(&["list", "--provisional", "--ids"]);
    success(&ids);
    assert_eq!(ids.stdout, b"random_features\n");
    let status = f.run(&["status", "--offline"]);
    success(&status);
    let report = String::from_utf8(status.stdout).unwrap();
    assert!(report.contains("pegma name random_features"));
    assert!(report.contains("pegma mv <id>\n"), "{report}");
    let bib = f.run(&["bib", "random_features"]);
    success(&bib);
    assert!(String::from_utf8_lossy(&bib.stderr).contains("provisional IDs"));
    success(&f.run(&["name", "random_features"]));
    let ids = f.run(&["list", "--provisional", "--ids"]);
    success(&ids);
    assert!(ids.stdout.is_empty());
}

#[test]
fn update_previews_reuse_cached_versions_and_defer_rate_limits() {
    let f = Fixture::new();
    success(&f.run(&["add", "https://arxiv.org/abs/2305.17310"]));
    let id = "example2023_a_b_random";
    let status = ["update-papers", "--dry-run", id];
    let before = fs::read(f.root().join("catalogue.yaml")).unwrap();
    let requests = f.requests();
    success(&f.run(&status));
    success(&f.run(&status));
    assert_eq!(f.requests(), requests + 1);
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), before);
    fs::remove_file(f.root().join(".git/pegma/paper-updates.json")).unwrap();
    fs::write(f.root().join("ratelimit"), "").unwrap();

    let limited = f.run(&status);
    assert_eq!(limited.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&limited.stderr).contains("HTTP 429"));
    assert_eq!(f.requests(), requests + 2);
    let deferred = f.run(&status);
    assert_eq!(deferred.status.code(), Some(1));
    // The provider cooldown also protects a store with no observations.
    fs::remove_file(f.root().join(".git/pegma/paper-updates.json")).unwrap();
    assert_eq!(f.run(&status).status.code(), Some(1));
    assert_eq!(f.requests(), requests + 2);
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), before);
}

#[test]
fn opt_in_retention_and_cached_revision_selection() {
    let f = Fixture::new();
    let id = "example2023_a_b_random";
    fs::write(f.root().join(".gitignore"), "/requests\n").unwrap();
    let config = f.root().join(".git/test-config/pegma");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.toml"),
        "reading_version = 'arxiv'\n[updates]\nkeep_revisions = true\n",
    )
    .unwrap();
    success(&f.run(&["add", "https://arxiv.org/abs/2305.17310"]));
    fs::write(
        f.root().join("feed.xml"),
        include_str!("fixtures/arxiv.xml").replace("2305.17310v2", "2305.17310v3"),
    )
    .unwrap();
    git::commit_fixture(f.root());
    let before = f.requests();
    success(&f.run(&["update", "--papers", "--available"]));
    assert_eq!(f.requests(), before);
    success(&f.run(&["update", "--papers", "--dry-run", id]));
    assert!(
        String::from_utf8_lossy(&f.run(&["outdated", id]).stdout).contains("arXiv v3 available")
    );
    success(&f.run(&["update", "--papers", "--available", id]));
    let paths = f.run(&["paths", id, "--pdf"]);
    success(&paths);
    let lines = String::from_utf8(paths.stdout).unwrap();
    assert!(
        lines.contains("2305.17310v2.pdf") && lines.contains("2305.17310v3.pdf"),
        "{lines}"
    );
    let exe = f.root().join("bin/xdg-open");
    fs::write(
        &exe,
        "#!/bin/sh\nprintf '%s' \"$1\" > \"$PEGMA_TEST_ROOT/.git/opened\"\n",
    )
    .unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    success(&f.run(&["open", id]));
    assert!(
        fs::read_to_string(f.root().join(".git/opened"))
            .unwrap()
            .ends_with("v3.pdf")
    );
    let older = f.run(&["open", id, "--arxiv", "2"]);
    success(&older);
    assert!(String::from_utf8_lossy(&older.stderr).contains("Local v3"));
    assert!(
        fs::read_to_string(f.root().join(".git/opened"))
            .unwrap()
            .ends_with("v2.pdf")
    );
    assert!(
        !String::from_utf8_lossy(&f.run(&["outdated", id]).stdout).contains("arXiv v3 available")
    );
}
