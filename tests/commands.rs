#![allow(clippy::unwrap_used, reason = "a test fails on the panic")]
#![cfg(unix)]
//! End-to-end: venues, citation graph, status, open targets and catalogue edits,
//! with curl and xdg-open replaced by scripts.
#[path = "support/git.rs"]
mod git;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};
mod support;

const VENUES: &str = r#"[{"externalIds": {"DBLP": "conf/icml/Example23", "DOI": "10.48550/arXiv.2305.17310"}, "publicationVenue": {"alternate_names": ["ICML"]}, "venue": "International Conference on Machine Learning", "year": 2022}, null]"#;
const REFERENCES: &str = r#"[
  {"paperId": "pa", "references": [
    {"paperId": "pb", "title": "Paper B", "year": 2023, "externalIds": {"ArXiv": "2309.00976"}},
    {"paperId": "px", "title": "Shared Background", "year": 2017, "externalIds": {"ArXiv": "1706.03762"}}]},
  {"paperId": "pb", "references": [
    {"paperId": "px", "title": "Shared Background", "year": 2017, "externalIds": {"ArXiv": "1706.03762"}}]}
]"#;

fn write_script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

struct Fixture {
    dir: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git::init(root);
        for dir in ["papers/a", "papers/b", "code/R", "bin", "fixtures"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        for id in ["a", "b"] {
            fs::write(
                root.join(format!("papers/{id}/citation.bib")),
                format!(
                    "@misc{{{id}, title={{Paper {id}}}, author={{Ada Lovelace}}, year={{2024}}}}\n"
                ),
            )
            .unwrap();
        }
        fs::write(root.join("papers/a/published.pdf"), support::pdf()).unwrap();
        // Markdown in the store that links to papers' files.
        fs::write(
            root.join("reading.md"),
            "See [A](papers/a/published.pdf) and [B](papers/b/citation.bib).\n",
        )
        .unwrap();
        fs::write(root.join("code/R/train.py"), "").unwrap();
        fs::write(
            root.join("catalogue.yaml"),
            r#"{repositories: {R: {path: code/R, url: "git@github.com:owner/r.git"}}, papers: {
  a: {title: "Paper A", methods: [A], directory: papers/a, citation: papers/a/citation.bib, abstract: "Code at https://github.com/owner/r.",
      sources: {arxiv: "https://arxiv.org/abs/2305.17310", proceedings: "https://proceedings.mlr.press/v1/a.html"},
      documents: [{path: papers/a/published.pdf, version: "Proceedings"}], implementations: [], related: []},
  b: {title: "Paper B", methods: [B], directory: papers/b, citation: papers/b/citation.bib,
      sources: {arxiv: "https://arxiv.org/abs/2309.00976"}, documents: [], implementations: [{repository: R, role: official}], related: []}}}
"#,
        )
        .unwrap();
        fs::write(root.join(".gitignore"), "/bin/\n/fixtures/\n/opened\n").unwrap();
        fs::write(
            root.join("fixtures/feed.xml"),
            include_str!("fixtures/arxiv.xml"),
        )
        .unwrap();
        fs::write(root.join("fixtures/venues.json"), VENUES).unwrap();
        fs::write(root.join("fixtures/references.json"), REFERENCES).unwrap();
        write_script(
            &root.join("bin/curl"),
            r#"#!/bin/sh
url=''
for arg in "$@"; do case "$arg" in https://*) url="$arg" ;; esac; done
case "$url" in
    *semanticscholar*fields=citationCount*)
        cat >> "$PEGMA_TEST_ROOT/fixtures/requests"
        cat "$PEGMA_TEST_ROOT/fixtures/counts.json" ;;
    *semanticscholar*fields=venue*) cat "$PEGMA_TEST_ROOT/fixtures/venues.json" ;;
    *semanticscholar*references*) cat "$PEGMA_TEST_ROOT/fixtures/references.json" ;;
    *) cat "$PEGMA_TEST_ROOT/fixtures/feed.xml" ;;
esac
"#,
        );
        write_script(
            &root.join("bin/xdg-open"),
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$PEGMA_TEST_ROOT/opened\"\n",
        );
        git::commit_fixture(root);
        Self { dir }
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn run(&self, args: &[&str]) -> Output {
        let mut paths: Vec<PathBuf> = vec![self.root().join("bin")];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        Command::new(env!("CARGO_BIN_EXE_pegma"))
            .env("PEGMA_BROWSER", "none")
            .args(args)
            .current_dir(self.root())
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("PEGMA_TEST_ROOT", self.root())
            .env("XDG_CACHE_HOME", self.root().join(".git/test-cache"))
            .env("XDG_CONFIG_HOME", self.root().join(".git/test-config"))
            .env_remove("OPENREVIEW_USERNAME")
            .env_remove("OPENREVIEW_PASSWORD")
            .env_remove("SEMANTIC_SCHOLAR_API_KEY")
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
    fn opened(&self) -> Vec<String> {
        fs::read_to_string(self.root().join("opened"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn venues_record_dois_and_dblp_confirmed_labels() {
    let f = Fixture::new();
    let before = fs::read(f.root().join("catalogue.yaml")).unwrap();
    let preview = f.ok(&["venues", "--dry-run", "a", "b"]);
    assert!(
        preview.contains("Would record venue: ICML 2023"),
        "{preview}"
    );
    assert!(
        preview.contains("Would record sources.published_version: https://doi.org/10.1234/a_b")
    );
    assert!(preview.contains("b: no published version found"));
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), before);
    f.ok(&["venues", "a", "b"]);
    let c = f.catalogue();
    assert_eq!(c["papers"]["a"]["venue"], "ICML 2023");
    assert_eq!(
        c["papers"]["a"]["sources"]["published_version"],
        "https://doi.org/10.1234/a_b"
    );
    assert!(c["papers"]["b"]["venue"].is_null());
    assert_eq!(f.ok(&["list", "--venue", "icml", "--ids"]), "a\n");
    assert!(f.ok(&["show", "a"]).contains("Venue: ICML 2023"));
    // Recorded venues are not overwritten.
    assert!(
        !f.ok(&["venues", "--dry-run", "a"])
            .contains("Would record venue")
    );
}

#[test]
fn citation_graph_reports_links_missing_papers_and_relates() {
    let f = Fixture::new();
    let out = f.ok(&["graph"]);
    assert!(out.contains("a: Paper A\n  cites: b\n"), "{out}");
    assert!(out.contains("b: Paper B\n  cited by: a\n"));
    assert!(out.contains("2× Shared Background (2017)"));
    assert!(out.contains("pegma add https://arxiv.org/abs/1706.03762"));
    assert!(out.contains("pegma relate a b"));
    assert_eq!(
        f.ok(&["graph", "--dot"]),
        "digraph citations {\n  rankdir=LR;\n  \"a\" -> \"b\";\n}\n"
    );
    f.ok(&["graph", "--relate"]);
    assert_eq!(f.catalogue()["papers"]["a"]["related"][0], "b");
    assert!(!f.ok(&["graph"]).contains("pegma relate"));
}

#[test]
fn status_and_open_targets() {
    let f = Fixture::new();
    let status = f.ok(&["status", "--offline"]);
    assert!(
        status.starts_with("2 papers, 1 repository; working tree clean\n"),
        "{status}"
    );
    assert!(status.contains("Papers without a PDF (1): b\n  pegma update-papers b\n"));
    assert!(status.contains("Papers without linked code (1): a\n"));
    assert!(status.contains("Preprints without a recorded venue (1): b\n"));
    // Without a command, pegma summarizes offline.
    assert_eq!(f.ok(&[]), status);

    // A paper named by ID or method, with one PDF, opens without the picker.
    f.ok(&["open", "a"]);
    f.ok(&["open", "A", "--published"]);
    f.ok(&["open", "a", "--web"]);
    f.ok(&["open", "paper b", "--web"]);
    f.ok(&["open", "b", "--code", "--web"]);
    let pdf = f
        .root()
        .join("papers/a/published.pdf")
        .canonicalize()
        .unwrap();
    assert_eq!(
        f.opened(),
        [
            pdf.to_str().unwrap(),
            pdf.to_str().unwrap(),
            "https://proceedings.mlr.press/v1/a.html",
            "https://arxiv.org/abs/2309.00976",
            "https://github.com/owner/r",
        ]
    );
    assert_eq!(f.run(&["open", "b"]).status.code(), Some(1));
    assert!(String::from_utf8_lossy(&f.run(&["open", "zzz"]).stderr).contains("No paper matches"));
    assert!(!f.run(&["open", "a", "--code"]).status.success());
    let editor = f.root().join("bin/editor");
    write_script(&editor, "#!/bin/sh\nprintf 'edited\\n' >> \"$1\"\n");
    // Local code opens in the editor too, as a directory.
    let seen = f.root().join("seen");
    write_script(
        &editor,
        &format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\n", seen.display()),
    );
    let output = Command::new(env!("CARGO_BIN_EXE_pegma"))
        .env("PEGMA_BROWSER", "none")
        .args(["open", "B", "--code"])
        .current_dir(f.root())
        .env("VISUAL", &editor)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        fs::read_to_string(&seen).unwrap(),
        format!(
            "{}\n",
            f.root().canonicalize().unwrap().join("code/R").display()
        )
    );
}

#[test]
fn catalogue_edits_through_the_cli() {
    let f = Fixture::new();
    f.ok(&["attach", "a", "R", "--role", "official"]);
    f.ok(&["relate", "a", "b", "--both"]);
    let c = f.catalogue();
    assert_eq!(c["papers"]["a"]["implementations"][0]["repository"], "R");
    assert_eq!(c["papers"]["b"]["related"][0], "a");
    // A collection without pegma.yaml is a store, which commits each change.
    let status = Command::new("git")
        .env("PEGMA", "test")
        .args(["status", "--porcelain"])
        .current_dir(f.root())
        .output()
        .unwrap();
    assert!(status.stdout.is_empty(), "{status:?}");
    fs::write(f.root().join("scratch.txt"), "").unwrap();
    assert!(
        !f.run(&["mv", "a"]).status.success(),
        "dirty tree must be refused"
    );
    fs::remove_file(f.root().join("scratch.txt")).unwrap();
    f.ok(&["mv", "a"]);
    assert!(
        f.root()
            .join("papers/lovelace2023_paper_a/published.pdf")
            .is_file()
    );
    assert_eq!(
        fs::read_to_string(f.root().join("reading.md")).unwrap(),
        "See [A](papers/a/published.pdf) and [B](papers/b/citation.bib).\n"
    );
    let c = f.catalogue();
    assert_eq!(c["papers"]["b"]["related"][0], "lovelace2023_paper_a");
    let check = f.ok(&["check", "--strict"]);
    assert!(check.ends_with("; 0 warnings\n"), "{check}");
    f.ok(&["rm", "b", "--code"]);
    assert!(!f.root().join("papers/b").exists());
    assert!(
        f.root().join("code/R").exists(),
        "R is still linked by renamed"
    );
    let check = f.ok(&["check", "--strict"]);
    assert!(check.ends_with("; 0 warnings\n"), "{check}");
}

#[test]
fn completion_prints_the_registration_script() {
    let f = Fixture::new();
    let exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_pegma")).unwrap();
    let script = f.ok(&["completion", "fish"]);
    assert!(
        script.contains(&format!("COMPLETE=fish {}", exe.display())),
        "{script}"
    );
    let bash = f.ok(&["completion", "bash"]);
    assert!(bash.contains("_clap_complete_pegma()"));
    assert!(f.ok(&["completion", "zsh"]).starts_with("#compdef pegma"));
    assert!(!f.run(&["completion", "tcsh"]).status.success());
}

#[test]
fn bash_completion_distinguishes_literal_words_from_directories() {
    let f = Fixture::new();
    let script = f.ok(&["completion", "bash"]);
    fs::write(f.root().join("bin/completion.bash"), script).unwrap();
    fs::create_dir(f.root().join("ICML 2024")).unwrap();
    fs::create_dir(f.root().join("a")).unwrap();
    fs::write(
        f.root().join("catalogue.yaml"),
        "papers: {a: {title: Example, venue: ICML 2024}}",
    )
    .unwrap();
    // Run the generated callback without a terminal. Record the options it
    // requests from Readline or ble.sh in the same invocation.
    let output = Command::new("bash")
        .args(["--noprofile", "--norc", "-c", r#"
set -e
source bin/completion.bash
compopt() { options+=" $*"; }
check() {
    local expected=$1 current=$2 options=
    shift 2
    local -a COMP_WORDS=(pegma "$@")
    local COMP_CWORD=$(($#)) COMP_TYPE=9
    _pegma_complete pegma "$current" "${COMP_WORDS[COMP_CWORD-1]}"
    if [[ ${#COMPREPLY[@]} != 1 || ${COMPREPLY[0]} != "$expected" || $options == *filenames* ]]; then
        declare -p COMP_WORDS COMPREPLY expected options >&2
        exit 1
    fi
    if [[ $BLE_VERSION ]]; then
        [[ $options == *ble/no-mark-directories* ]]
    fi
}
BLE_VERSION=
check a a open a
check 'ICML\ 2024' IC list --venue IC
check 'ICML\ 2024' 'ICML\ 2' list --venue 'ICML\ 2'
check 'ICML 2024' IC list --venue '"IC'
check 'ICML\ 2024/' IC -C IC
BLE_VERSION=0.4
check a a open a
check 'ICML 2024' "'ICML 2'" list --venue "'ICML 2'"
check 'ICML 2024/' IC -C IC
"#])
        .current_dir(f.root())
        .env_remove("BASH_ENV")
        .env_remove("PEGMA_STORE")
        .env("XDG_CONFIG_HOME", f.root().join(".git/test-config"))
        .output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn links_prints_the_work_title_and_distinct_browser_links() {
    let f = Fixture::new();
    let root = f.root();
    let path = root.join("catalogue.yaml");
    let mut catalogue: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    let paper = &mut catalogue["papers"]["a"];
    paper["related"] = serde_yaml::from_str("[b]").unwrap();
    paper["implementations"] = serde_yaml::from_str("[{repository: R, role: official}]").unwrap();
    let proceedings = "https://proceedings.neurips.cc/paper_files/paper/2017/hash/f22e4747da1aa27e363d86d40ff442fe-Abstract.html";
    paper["sources"]["proceedings"] = proceedings.into();
    paper["sources"]["pdf"] = "https://example.org/published.pdf".into();
    paper["documents"][0]["source"] = "https://example.org/published.pdf".into();
    paper["documents"][0]["landing_page"] = proceedings.into();
    fs::write(root.join("papers/a/preprint.pdf"), support::pdf()).unwrap();
    paper["documents"].as_sequence_mut().unwrap().insert(0, serde_yaml::from_str(
        "{path: papers/a/preprint.pdf, source: 'https://arxiv.org/pdf/2305.17310v2', arxiv: {id: '2305.17310', version: 2}}"
    ).unwrap());
    fs::write(&path, serde_yaml::to_string(&catalogue).unwrap()).unwrap();

    assert_eq!(
        f.ok(&["links", "a", "--pdf"]),
        "https://arxiv.org/pdf/2305.17310v2\nhttps://example.org/published.pdf\n"
    );
    let arxiv = "https://arxiv.org/abs/2305.17310";
    assert_eq!(f.ok(&["links", "a", "--arxiv"]), format!("{arxiv}\n"));
    let scholar = "https://scholar.google.com/scholar?q=%22Paper+A%22";
    let code = "https://github.com/owner/r";
    assert_eq!(
        f.ok(&["links", "A"]),
        format!(
            "Paper A\n  arXiv           {arxiv}\n  NeurIPS 2017    {proceedings}\n  Google Scholar  {scholar}\n  Official code   {code}\n"
        )
    );
    f.ok(&["open", "A"]);
    f.ok(&["open", "A", "--arxiv"]);
    f.ok(&["open", "A", "--arxiv", "2"]);
    assert!(!f.run(&["open", "A", "--arxiv", "1"]).status.success());
    assert!(!f.run(&["open", "A", "--arxiv", "0"]).status.success());
    assert!(
        !f.run(&["open", "A", "--versions", "--published"])
            .status
            .success()
    );
    let opened = f.opened();
    assert_eq!(opened.len(), 3);
    assert!(opened[0].ends_with("published.pdf"));
    assert!(opened[1].ends_with("preprint.pdf"));
    assert_eq!(opened[1], opened[2]);
    let shown = f.ok(&["show", "A"]);
    assert!(shown.contains("arXiv v2 · PDF"));
    let labelled = f.ok(&["links", "A"]);
    assert_eq!(
        shown.split_once("\nLinks:\n").unwrap().1,
        labelled.strip_prefix("Paper A\n").unwrap()
    );
    assert!(!shown.contains('\x1b'));
    let output: serde_json::Value = serde_json::from_str(&f.ok(&["links", "--json", "A"])).unwrap();
    assert_eq!(
        output,
        serde_json::json!({
            "id": "a", "title": "Paper A",
            "urls": [
                {"label": "arXiv", "url": arxiv},
                {"label": "NeurIPS 2017", "url": proceedings},
                {"label": "Google Scholar", "url": scholar},
                {"label": "Official code", "url": code}
            ]
        })
    );
    assert_eq!(
        f.ok(&["links", "A", "--null"]),
        format!("{arxiv}\0{proceedings}\0{scholar}\0{code}\0")
    );
    let full = f.ok(&["show", "A", "--full"]);
    assert!(full.contains(labelled.strip_prefix("Paper A\n").unwrap()));
    assert!(full.contains("b — Paper B"));
    assert!(full.contains("git@github.com:owner/r.git"));
    for url in [
        scholar,
        code,
        proceedings,
        arxiv,
        "https://example.org/published.pdf",
        "https://arxiv.org/pdf/2305.17310v2",
        "https://arxiv.org/html/2305.17310",
    ] {
        assert_eq!(
            full.lines().filter(|line| line.ends_with(url)).count(),
            1,
            "{full}"
        );
    }
    for args in [&["paths", "a"][..], &["paths", "a", "--pdf"]] {
        for path in f.ok(args).lines() {
            assert!(full.contains(path), "{full}");
        }
    }
    for relative in [false, true] {
        let read = |command| {
            let mut args = vec![command, "A", "--json"];
            if relative {
                args.push("--relative");
            }
            serde_json::from_str::<serde_json::Value>(&f.ok(&args)).unwrap()
        };
        let record = read("show");
        assert_eq!(record["urls"], output["urls"]);
        assert_eq!(record["locations"], read("paths")["locations"]);
        assert_eq!(
            record["additional_urls"],
            serde_json::json!([
                {"label":"PDF","url":"https://arxiv.org/pdf/2305.17310v2"},
                {"label":"PDF","url":"https://example.org/published.pdf"},
                {"label":"HTML (unverified)","url":"https://arxiv.org/html/2305.17310"}
            ])
        );
    }
    assert!(!root.join("fixtures/requests").exists());
    for flag in ["--web", "--tex", "--published", "--relative"] {
        assert!(!f.run(&["links", "A", flag]).status.success(), "{flag}");
    }
}

#[test]
fn scholar_targets_share_a_quoted_encoded_search() {
    let f = Fixture::new();
    let mut c = f.catalogue();
    c["papers"]["b"]["title"] = "A & B: C++ #1? α".into();
    fs::write(
        f.root().join("catalogue.yaml"),
        serde_json::to_string(&c).unwrap(),
    )
    .unwrap();
    let url = "https://scholar.google.com/scholar?q=%22A+%26+B%3A+C%2B%2B+%231%3F+%CE%B1%22";
    assert_eq!(
        f.ok(&["links", "B", "--google-scholar"]),
        format!("{url}\n")
    );
    let json: serde_json::Value =
        serde_json::from_str(&f.ok(&["links", "b", "--google-scholar", "--json"])).unwrap();
    assert_eq!(json["locations"][0], url);
    f.ok(&["open", "C++", "--google-scholar"]);
    assert_eq!(f.opened(), [url]);
    for command in ["open", "links"] {
        for flag in ["--web", "--pdf", "--code", "--html", "--tex", "--published"] {
            assert_eq!(
                f.run(&[command, "a", "--google-scholar", flag])
                    .status
                    .code(),
                Some(2)
            );
        }
    }
    assert_eq!(
        f.run(&["links", "b", "--paper", "--google-scholar"])
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn paths_name_a_papers_directory_code_and_files() {
    let f = Fixture::new();
    // An ID, a method (any case) or unique text all name the paper.
    for term in ["b", "B", "paper b"] {
        assert_eq!(
            f.ok(&["paths", term, "--relative"]),
            "papers/b\ncode/R\n",
            "{term}"
        );
    }
    let root = f.root().canonicalize().unwrap();
    assert_eq!(
        f.ok(&["paths", "a", "--pdf"]),
        format!("{}/papers/a/published.pdf\n", root.display())
    );
    for command in ["open", "paths"] {
        let removed = f.run(&[command, "a", "--notes"]);
        assert_eq!(removed.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&removed.stderr).contains("unexpected argument '--notes'"));
    }
    let none = f.run(&["paths", "a", "--code"]);
    assert_eq!(none.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&none.stderr).contains("a has no linked code"));
    // Several matches outside a terminal list the candidates instead of guessing.
    let several = f.run(&["paths", "paper"]);
    assert_eq!(several.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&several.stderr).contains("matches several papers"));
    assert!(!f.run(&["paths", "zzz"]).status.success());
    assert_eq!(
        f.ok(&["links", "b", "--code"]),
        "https://github.com/owner/r\n"
    );
    assert_eq!(
        f.ok(&["links", "a", "--paper"]),
        "https://proceedings.mlr.press/v1/a.html\n"
    );
    // show takes the same terms; its JSON has every path resolved.
    let summary = f.ok(&["show", "B"]);
    assert!(summary.starts_with("Paper B\nb\n"), "{summary}");
    assert!(summary.contains("R (official)"), "{summary}");
    assert!(!summary.contains("code/R"), "{summary}");
    let summary = f.ok(&["show", "a"]);
    assert!(summary.contains("Proceedings · PDF"), "{summary}");
    for heading in ["Code:", "Sources:", "Abstract:"] {
        assert!(!summary.contains(heading), "{summary}");
    }
    let json: serde_json::Value =
        serde_json::from_str(&f.ok(&["show", "paper b", "--json", "--relative"])).unwrap();
    assert_eq!(json["record"]["title"], "Paper B");
    assert_eq!(json["code"][0]["role"], "official");
    assert_eq!(json["code"][0]["url"], "https://github.com/owner/r");
    assert!(json.get("notes").is_none());
    let json: serde_json::Value = serde_json::from_str(&f.ok(&["show", "a", "--json"])).unwrap();
    assert_eq!(json["abstract"], "Code at https://github.com/owner/r.");
    assert!(
        f.ok(&["show", "a", "--full"])
            .contains("Abstract:\n  Code at https://github.com/owner/r.")
    );
    assert_eq!(f.ok(&["show", "--id", "B"]), "b\n");
    for (args, status) in [
        (vec!["show", "--id", "paper"], Some(2)),
        (vec!["show", "--id", "zzz"], Some(1)),
        (vec!["show", "--id", "--json", "a"], Some(2)),
        (vec!["show", "--full", "--json", "a"], Some(2)),
    ] {
        let output = f.run(&args);
        assert_eq!(output.status.code(), status, "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
    }
    for command in [
        &["show", "--id"][..],
        &["show", "--full"],
        &["show", "--json", "--relative"],
        &["paths", "--pdf"],
        &["paths", "--json", "--code"],
        &["open", "--pdf"],
        &["open", "--web"],
    ] {
        let output = f.run(command);
        assert_eq!(output.status.code(), Some(1), "{command:?}");
        assert!(output.stdout.is_empty(), "{command:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("The paper picker needs a terminal"),
            "{command:?}: {output:?}"
        );
    }
    let locations: serde_json::Value =
        serde_json::from_str(&f.ok(&["paths", "--json", "--relative", "B"])).unwrap();
    assert_eq!(
        locations,
        serde_json::json!({"id": "b", "locations": ["papers/b", "code/R"]})
    );
    let web: serde_json::Value =
        serde_json::from_str(&f.ok(&["links", "--json", "--code", "B"])).unwrap();
    assert_eq!(
        web,
        serde_json::json!({"id": "b", "locations": ["https://github.com/owner/r"]})
    );
    let output = f.run(&["paths", "--json", "--pdf", "B"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(!f.run(&["paths", "--json", "--null", "B"]).status.success());

    // grep searches abstracts; find-code scans them.
    assert_eq!(
        f.ok(&["grep", "OWNER/R"]),
        "a:abstract:Code at https://github.com/owner/r.\n"
    );
    let found: serde_json::Value =
        serde_json::from_str(&f.ok(&["grep", "OWNER/R", "--json"])).unwrap();
    assert_eq!(
        found,
        serde_json::json!([{"papers": ["a"], "kind": "abstract", "path": null, "line": null, "page": null,
            "column": 28, "section": null, "web": null, "text": "Code at https://github.com/owner/r.",
            "before": [], "after": []}])
    );
    assert_eq!(f.run(&["grep", "nothing-like-this"]).status.code(), Some(1));
    let none = f.run(&["grep", "nothing-like-this", "--json"]);
    assert_eq!(
        (none.status.code(), &none.stdout[..]),
        (Some(1), &b"[]\n"[..])
    );
    assert!(f.ok(&["find-code", "a"]).contains("owner/r"));
}

#[test]
fn grep_searches_pdf_text_by_page_and_caches_it() {
    let f = Fixture::new();
    fs::write(
        f.root().join("papers/a/published.pdf"),
        support::text_pdf(&["An introduction.", "A constant key is used."]),
    )
    .unwrap();
    // pdftotext ends each page's text with a blank line.
    let found = f.ok(&["grep", "--pdf", "constant KEY", "--context", "2"]);
    assert_eq!(
        found,
        "papers/a/published.pdf-p1:1-An introduction.\n\
         papers/a/published.pdf-p1:2-\n\
         papers/a/published.pdf:p2:1:A constant key is used.\n"
    );
    let json: serde_json::Value =
        serde_json::from_str(&f.ok(&["grep", "--pdf", "constant key", "--json", "--relative"]))
            .unwrap();
    assert_eq!(json[0]["kind"], "pdf");
    assert_eq!((&json[0]["page"], &json[0]["line"]), (&2.into(), &1.into()));
    // The text is cached by the PDF's hash, and an unchanged PDF is not read again.
    let cache = f.root().join(".git/pegma/text");
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
    assert!(f.root().join(".git/pegma/text.json").is_file());
    assert_eq!(
        f.run(&["grep", "--pdf", "absent words"]).status.code(),
        Some(1)
    );
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
}

#[test]
fn merge_folds_a_duplicate_paper_into_another() {
    let f = Fixture::new();
    fs::write(f.root().join("papers/b/extra.pdf"), support::pdf()).unwrap();
    fs::write(f.root().join("reading.md"), "[B](papers/b/extra.pdf)\n").unwrap();
    let mut c = f.catalogue();
    c["papers"]["b"]["documents"] =
        serde_json::json!([{"path": "papers/b/extra.pdf", "version": "Workshop"}]);
    c["papers"]["b"]["methods"] = serde_json::json!(["a", "B"]);
    c["papers"]["b"]["sources"]["openreview"] = "https://openreview.net/forum?id=x".into();
    fs::write(
        f.root().join("catalogue.yaml"),
        serde_yaml::to_string(&c).unwrap(),
    )
    .unwrap();
    for args in [&["add", "-A"][..], &["commit", "-qm", "Second copy"]] {
        Command::new("git")
            .env("PEGMA", "test")
            .args(args)
            .current_dir(f.root())
            .status()
            .unwrap();
    }
    let before = fs::read(f.root().join("catalogue.yaml")).unwrap();
    let preview = f.ok(&["merge", "a", "b", "--dry-run"]);
    assert!(
        preview.contains("Move: papers/b/extra.pdf -> papers/a/extra.pdf"),
        "{preview}"
    );
    assert!(preview.contains("sources.arxiv keeps"), "{preview}");
    assert_eq!(fs::read(f.root().join("catalogue.yaml")).unwrap(), before);

    f.ok(&["merge", "a", "b"]);
    let c = f.catalogue();
    assert!(c["papers"]["b"].is_null());
    let a = &c["papers"]["a"];
    assert_eq!(a["methods"], serde_json::json!(["A", "B"]));
    assert_eq!(a["implementations"][0]["repository"], "R");
    assert_eq!(
        a["sources"]["openreview"],
        "https://openreview.net/forum?id=x"
    );
    assert_eq!(a["documents"][1]["path"], "papers/a/extra.pdf");
    assert!(f.root().join("papers/a/extra.pdf").is_file());
    assert!(!f.root().join("papers/b").exists());
    // The merge keeps the user's Markdown and a's abstract.
    assert_eq!(
        fs::read_to_string(f.root().join("reading.md")).unwrap(),
        "[B](papers/b/extra.pdf)\n"
    );
    assert_eq!(a["abstract"], "Code at https://github.com/owner/r.");
    f.ok(&["check"]);
}

#[test]
fn legacy_citations_migrate_on_preference_and_histories_survive_merge() {
    let f = Fixture::new();
    // These old collections have only citation.bib and need no bulk migration.
    assert!(
        f.ok(&["bib", "--list-versions", "a"])
            .contains("preprint (preferred)")
    );
    f.ok(&["bib", "--prefer", "preprint", "a"]);
    f.ok(&["bib", "--prefer", "preprint", "b"]);
    f.ok(&["merge", "a", "b"]);
    let history: serde_json::Value = serde_yaml::from_str(
        &fs::read_to_string(f.root().join("papers/a/citation.versions.yaml")).unwrap(),
    )
    .unwrap();
    assert_eq!(history["records"].as_object().unwrap().len(), 2);
    assert!(
        f.ok(&["bib", "--version", "preprint-2", "a"])
            .contains("Paper b")
    );
}

#[test]
fn citation_counts_are_explicit_cached_and_sortable() {
    let f = Fixture::new();
    let root = f.root();
    let response = root.join("fixtures/counts.json");
    let log = root.join("fixtures/requests");
    fs::write(&response, r#"[{"citationCount":0},{"citationCount":34}]"#).unwrap();
    let plain = f.ok(&["show", "a"]);
    assert!(plain.contains("Authors: Ada Lovelace\nYear: 2024"));
    assert!(plain.contains("Cited by: — (run with --metrics)"));
    f.ok(&["metrics", "--offline"]);
    assert_eq!(
        f.run(&["metrics", "--offline", "--refresh"]).status.code(),
        Some(2)
    );
    assert_eq!(
        f.run(&["show", "--id", "--metrics", "a"]).status.code(),
        Some(2)
    );
    assert_eq!(f.run(&["metrics", "a", "paper"]).status.code(), Some(2));
    assert!(!log.exists());
    let rows: serde_json::Value =
        serde_json::from_str(&f.ok(&["metrics", "A", "paper b", "--sort", "citations", "--json"]))
            .unwrap();
    assert_eq!(rows[0]["id"], "b");
    assert_eq!(rows[0]["metrics"]["provider"], "Semantic Scholar");
    assert_eq!(rows[0]["metrics"]["citation_count"], 34);
    assert_eq!(rows[0]["metrics"]["stale"], false);
    assert_eq!(rows[1]["metrics"]["citation_count"], 0);
    let requests = fs::read_to_string(&log).unwrap();
    assert!(requests.contains("arXiv:2305.17310") && requests.contains("arXiv:2309.00976"));
    assert_eq!(requests.matches("data =").count(), 1);
    assert!(
        f.ok(&["show", "a"])
            .contains("Cited by: 0 (Semantic Scholar")
    );
    assert!(f.ok(&["show", "b", "--metrics"]).contains("Cited by: 34"));
    for args in [
        &["show", "b", "--full"][..],
        &["show", "b", "--full", "--metrics"],
    ] {
        let full = f.ok(args);
        assert!(full.contains("Cited by: 34") && full.contains("Google Scholar"));
    }
    let shown: serde_json::Value = serde_json::from_str(&f.ok(&["show", "b", "--json"])).unwrap();
    assert_eq!(shown["authors"], serde_json::json!(["Ada Lovelace"]));
    assert_eq!(shown["year"], 2024);
    assert_eq!(shown["metrics"], rows[0]["metrics"]);
    assert!(!shown["citations"].is_null());
    assert_eq!(f.ok(&["list", "--sort", "citations", "--ids"]), "b\na\n");
    assert_eq!(f.ok(&["list", "--ids"]), "a\nb\n");
    assert_eq!(fs::read_to_string(log).unwrap(), requests);
    fs::write(response, r#"[{"citationCount":99}]"#).unwrap();
    assert!(f.ok(&["metrics", "a", "--refresh"]).contains("99"));
    assert_eq!(f.ok(&["list", "--sort", "citations", "--ids"]), "a\nb\n");
}

#[test]
fn failed_metric_requests_preserve_old_counts_and_the_checkout() {
    let f = Fixture::new();
    let root = f.root();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .unwrap()
            .stdout
    };
    let head = git(&["rev-parse", "HEAD"]);
    let before = f.catalogue();
    let response = root.join("fixtures/counts.json");
    let cache = root.join(".git/pegma/semantic-scholar.json");
    fs::write(&response, r#"[{"citationCount":42}]"#).unwrap();
    assert!(f.ok(&["show", "a", "--metrics"]).contains("Cited by: 42"));
    let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
    old["arXiv:2305.17310"]["checked_at"] = 1.into();
    let bytes = serde_json::to_vec(&old).unwrap();
    fs::write(&cache, &bytes).unwrap();
    assert!(f.ok(&["show", "a"]).contains("1970-01-01, stale"));
    for invalid in [
        r#"[{"citationCount":"N/A"}]"#,
        "[null]",
        "[]",
        "bad response",
    ] {
        fs::write(&response, invalid).unwrap();
        let out = f.run(&["metrics", "a", "--json"]);
        assert!(!out.status.success());
        let stale: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(stale[0]["metrics"]["citation_count"], 42);
        assert_eq!(stale[0]["metrics"]["stale"], true);
        assert_eq!(fs::read(&cache).unwrap(), bytes);
    }
    fs::remove_file(&response).unwrap();
    let out = f.run(&["show", "a", "--metrics"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Cited by: 42"));
    assert_eq!(fs::read(cache).unwrap(), bytes);
    assert_eq!(f.catalogue(), before);
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert!(git(&["status", "--porcelain"]).is_empty());
}

#[test]
fn metrics_use_doi_when_needed_and_keep_unknown_distinct_from_zero() {
    let f = Fixture::new();
    let root = f.root();
    let mut c = f.catalogue();
    c["papers"]["a"]["sources"] = serde_json::json!({"doi":"https://doi.org/10.1145/X"});
    c["papers"]["b"]["sources"] = serde_json::json!({});
    fs::write(
        root.join("catalogue.yaml"),
        serde_json::to_string(&c).unwrap(),
    )
    .unwrap();
    fs::write(root.join("fixtures/counts.json"), "[null]").unwrap();
    let rows: serde_json::Value = serde_json::from_str(&f.ok(&["metrics", "--json"])).unwrap();
    assert!(rows[0]["metrics"]["citation_count"].is_null());
    assert!(rows[0]["metrics"]["retrieved"].is_string());
    assert!(rows[1]["metrics"].is_null());
    assert!(
        f.ok(&["show", "a", "--metrics"])
            .contains("Cited by: unknown")
    );
    assert!(!f.ok(&["show", "b"]).contains("Cited by:"));
    let out = f.run(&["show", "b", "--metrics"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("arXiv ID or DOI"));
    let log = fs::read_to_string(root.join("fixtures/requests")).unwrap();
    assert!(log.contains("DOI:10.1145/X"));
    assert_eq!(log.matches("data =").count(), 1);
}

#[test]
fn paths_and_links_keep_local_and_online_targets_separate() {
    let f = Fixture::new();
    for name in ["where", "link", "unlink"] {
        assert_eq!(f.run(&[name, "--help"]).status.code(), Some(2));
    }
    for flag in [
        "--paper",
        "--arxiv",
        "--html",
        "--google-scholar",
        "--doi",
        "--web",
    ] {
        assert_eq!(f.run(&["paths", "a", flag]).status.code(), Some(2));
    }
    for flag in ["--pdf", "--doi"] {
        let out = f.run(&["links", "a", flag]);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
    }
    let mut c = f.catalogue();
    c["repositories"]["R"]["url"] = "ssh://git@github.com/owner/r.git".into();
    c["papers"]["b"]["sources"]["web"] = "/private/path".into();
    c["papers"]["a"]["sources"]["doi"] = "https://doi.org/10.1234/paper".into();
    c["papers"]["a"]["documents"][0]["source"] = "/private/paper.pdf".into();
    fs::write(
        f.root().join("catalogue.yaml"),
        serde_json::to_string(&c).unwrap(),
    )
    .unwrap();
    let invalid = f.run(&["links", "b", "--paper"]);
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stdout.is_empty());
    assert_eq!(
        f.ok(&["links", "b", "--code"]),
        "https://github.com/owner/r\n"
    );
    assert_eq!(
        f.ok(&["links", "a", "--doi", "--null"]),
        "https://doi.org/10.1234/paper\0"
    );
    assert_eq!(f.run(&["links", "a", "--pdf"]).status.code(), Some(1));
    assert_eq!(
        f.ok(&["paths", "a", "--relative", "--pdf", "--null"]),
        "papers/a/published.pdf\0"
    );
}

#[test]
fn attach_and_detach_by_repository_id_only_change_the_relationship() {
    let f = Fixture::new();
    let path = f.root().join("catalogue.yaml");
    let head = || {
        Command::new("git")
            .current_dir(f.root())
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout
    };
    let initial = head();
    let before = fs::read(&path).unwrap();
    f.ok(&["attach", "a", "R", "--dry-run"]);
    for args in [
        &["attach", "a", "R", "--version", "test"][..],
        &["attach", "a", "missing", "--role", "official"],
        &["detach", "a", "R"],
    ] {
        assert!(!f.run(args).status.success());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(head(), initial);
    f.ok(&["attach", "a", "R"]);
    assert_ne!(head(), initial);
    assert_eq!(
        f.catalogue()["papers"]["a"]["implementations"][0]["role"],
        "reference"
    );
    f.ok(&["attach", "a", "R", "--role", "official"]);
    let attached = head();
    let linked = fs::read(&path).unwrap();
    f.ok(&["attach", "a", "R"]);
    f.ok(&["detach", "a", "R", "--dry-run"]);
    assert_eq!(fs::read(&path).unwrap(), linked);
    assert_eq!(head(), attached);
    let notes = f.root().join("reading.md");
    fs::write(&notes, "my edits").unwrap();
    f.ok(&["detach", "a", "R"]);
    assert_eq!(head(), attached);
    assert_eq!(fs::read_to_string(notes).unwrap(), "my edits");
    assert_eq!(
        f.catalogue()["papers"]["a"]["implementations"],
        serde_json::json!([])
    );
    assert!(f.root().join("code/R/train.py").exists());
    assert_eq!(
        f.ok(&["links", "b", "--code"]),
        "https://github.com/owner/r\n"
    );
}

#[test]
fn discovery_checks_once_then_warns_offline_without_changing_files() {
    let f = Fixture::new();
    let root = f.root();
    let before = fs::read(root.join("catalogue.yaml")).unwrap();
    fs::write(
        root.join("fixtures/counts.json"),
        r#"[{"citationCount":17,"externalIds":{"DOI":"10.1234/a_b"},"venue":"Test conference"}]"#,
    )
    .unwrap();
    let notices = f.ok(&["outdated", "a", "--refresh", "--json"]);
    let report: serde_json::Value = serde_json::from_str(&notices).unwrap();
    assert!(
        report["papers"]["a"][0]
            .as_str()
            .unwrap()
            .contains("arXiv v2 available"),
        "{notices}"
    );
    let log = root.join("fixtures/requests");
    let requests = fs::read(&log).unwrap();
    write_script(
        &root.join("bin/curl"),
        "#!/bin/sh\necho called >> \"$PEGMA_TEST_ROOT/fixtures/requests\"\nexit 1\n",
    );
    assert_eq!(f.ok(&["outdated", "a", "--refresh", "--json"]), notices);
    assert!(f.ok(&["show", "a"]).contains("arXiv v2 available"));
    assert!(f.ok(&["show", "a"]).contains("Cited by: 17"));
    assert!(f.ok(&["list", "--json"]).contains("arXiv v2 available"));
    assert_eq!(f.ok(&["list", "--ids"]), "a\nb\n");
    let opened = f.run(&["open", "a"]);
    assert!(opened.status.success());
    assert!(String::from_utf8_lossy(&opened.stderr).contains("arXiv v2 available"));
    assert!(
        f.ok(&["update", "a", "--papers", "--dry-run"])
            .contains("arXiv v2 available")
    );
    f.ok(&["venues", "a", "--dry-run"]);
    assert_eq!(fs::read(log).unwrap(), requests);
    assert_eq!(fs::read(root.join("catalogue.yaml")).unwrap(), before);
}

#[test]
fn schedule_previews_quote_the_store_and_do_not_write_units() {
    let f = Fixture::new();
    let preview = f.ok(&["schedule", "enable", "--dry-run"]);
    assert!(preview.contains("outdated --refresh"));
    assert!(!preview.contains("--available"));
    let preview = f.ok(&["schedule", "enable", "--dry-run", "--notify", "--apply"]);
    assert!(preview.contains("outdated --refresh --notify"));
    assert!(preview.contains("update --papers --available"));
    assert!(f.ok(&["schedule", "status"]).contains("No Pegma schedule"));
    assert!(!f.root().join(".git/test-config/systemd").exists());
}

#[test]
fn discovery_budget_resumes_and_does_not_query_a_provider_twice() {
    let f = Fixture::new();
    let config = f.root().join(".git/test-config/pegma");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.toml"),
        "[updates]\nper_run = 1\ndaily_requests = 2\n",
    )
    .unwrap();
    fs::write(
        f.root().join("fixtures/counts.json"),
        r#"[{"citationCount":42}]"#,
    )
    .unwrap();
    let first = f.run(&["outdated", "a", "--refresh"]);
    assert!(!first.status.success());
    assert!(String::from_utf8_lossy(&first.stderr).contains("budget exhausted"));
    assert!(f.ok(&["outdated", "a"]).contains("arXiv v2"));
    assert!(!f.root().join("fixtures/requests").exists());
    assert!(f.ok(&["outdated", "a", "--refresh"]).contains("arXiv v2"));
    assert!(f.ok(&["show", "a"]).contains("Cited by: 42"));
    let third = f.run(&["outdated", "b", "--refresh"]);
    assert!(!third.status.success());
    assert!(String::from_utf8_lossy(&third.stderr).contains("Daily discovery request budget"));
}

#[test]
fn doi_and_conditional_website_checks_preserve_local_files() {
    let f = Fixture::new();
    let config = f.root().join(".git/test-config/pegma");
    fs::create_dir_all(&config).unwrap();
    let mut c = f.catalogue();
    c["papers"]["a"]["sources"] =
        serde_json::json!({"published_version":"https://doi.org/10.1234/item"});
    c["papers"]["a"]["documents"][0]["source"] = "https://press.example.org/paper.pdf".into();
    fs::write(
        f.root().join("catalogue.yaml"),
        serde_json::to_vec(&c).unwrap(),
    )
    .unwrap();
    let pdf = f.root().join("papers/a/published.pdf");
    let before = fs::read(&pdf).unwrap();
    write_script(
        &f.root().join("bin/curl"),
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$PEGMA_TEST_ROOT/fixtures/network"
while [ $# -gt 0 ]; do
case "$1" in
    --output) shift; out="$1" ;;
    https://*) url="$1" ;;
    'If-None-Match: "rev1"') validator=yes ;;
esac
shift
done
case "$url" in
  *semanticscholar*) cat >/dev/null; echo '[{"citationCount":10}]' ;;
  *crossref*) echo '{"message":{"DOI":"10.1234/item","updated-by":[{"DOI":"10.1234/erratum","type":"correction"}]}}' > "$out"; printf 200 ;;
  *press.example.org*)
    if [ "$validator" = yes ]; then printf '304\n{}'; exit; fi
    cp "$PEGMA_TEST_ROOT/papers/a/published.pdf" "$out"
    printf '\n%% changed\n' >> "$out"
    printf '200\n%s' '{"etag":["\"rev1\""]}' ;;
  *) exit 1 ;;
esac
"#,
    );
    let args = ["outdated", "--refresh", "a"];
    let first = f.ok(&args);
    assert!(first.contains("Crossref correction notice"), "{first}");
    assert!(!first.contains("Publisher PDF"));
    fs::write(
        config.join("config.toml"),
        "[updates]\nwebsites = ['press.example.org']\n",
    )
    .unwrap();
    assert!(f.ok(&args).contains("Publisher PDF differs"));
    let path = f.root().join(".git/pegma/discovery.json");
    let mut cache: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (key, obs) in cache.as_object_mut().unwrap() {
        if key.starts_with("site:") {
            obs["checked"] = 0.into();
        }
    }
    fs::write(&path, serde_json::to_vec(&cache).unwrap()).unwrap();
    assert!(f.ok(&args).contains("Publisher PDF differs"));
    let log = fs::read_to_string(f.root().join("fixtures/network")).unwrap();
    assert_eq!(log.matches("press.example.org").count(), 2);
    assert!(log.contains("If-None-Match: \"rev1\""), "{log}");
    assert_eq!(log.matches("api.crossref.org").count(), 1);
    assert_eq!(fs::read(pdf).unwrap(), before);
}

#[test]
fn schedule_manages_only_its_own_units() {
    let f = Fixture::new();
    write_script(
        &f.root().join("bin/systemctl"),
        r#"#!/bin/sh
echo "$@" >> "$PEGMA_TEST_ROOT/fixtures/systemctl"
"#,
    );
    let units = f.root().join(".git/test-config/systemd/user");
    let timer = units.join("pegma-updates.timer");
    let service = units.join("pegma-updates.service");
    f.ok(&["schedule", "enable", "--notify"]);
    assert!(f.ok(&["schedule", "status"]).contains("--refresh --notify"));
    assert!(!f.run(&["schedule", "enable", "--apply"]).status.success());
    f.ok(&["schedule", "disable", "--dry-run"]);
    assert!(timer.exists() && service.exists());
    f.ok(&["schedule", "disable"]);
    assert!(!timer.exists() && !service.exists());
    let calls = fs::read_to_string(f.root().join("fixtures/systemctl")).unwrap();
    assert!(calls.contains("--user enable --now pegma-updates.timer"));
    assert!(calls.contains("--user disable --now pegma-updates.timer"));
    fs::write(&timer, "custom").unwrap();
    assert!(!f.run(&["schedule", "enable"]).status.success());
    assert!(!f.run(&["schedule", "disable"]).status.success());
    assert!(!service.exists());
    assert_eq!(fs::read_to_string(timer).unwrap(), "custom");
}

fn completions(f: &Fixture, shell: &str, words: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_pegma"))
        .current_dir(f.root())
        .env_remove("PEGMA_STORE")
        .env("XDG_CONFIG_HOME", f.root().join(".git/test-config"))
        .env("COMPLETE", shell)
        .env("_CLAP_COMPLETE_INDEX", words.len().to_string())
        .args(["--", "pegma"])
        .args(words)
        .output()
        .unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn completion_respects_collection_and_global_options() {
    let f = Fixture::new();
    let shelf = f.root().join("project");
    fs::create_dir(&shelf).unwrap();
    fs::write(shelf.join("pegma.yaml"), "store: ..\nshelf: project\n").unwrap();
    fs::write(
        shelf.join("catalogue.yaml"),
        "papers: {only: {title: Shelf paper}}",
    )
    .unwrap();
    let fish = |args: &[&str]| completions(&f, "fish", args);
    assert!(fish(&["-C", "project", "open", "on"]).contains("only\tShelf paper"));
    assert!(!fish(&["-C", "project", "open", "a"]).contains("Paper A"));
    assert!(fish(&["-C", "project", "show", "--in-store", "a"]).contains("a\tPaper A"));
    assert!(fish(&["-C", "project", "include", "b"]).contains("b\tPaper B"));
    assert_eq!(
        completions(
            &f,
            "bash",
            &["-C", "project", "--store", "..", "--in-store", "open", "a"]
        ),
        "a"
    );
    assert!(fish(&["-C", "missing", "show", "a"]).is_empty());
    assert!(fish(&["code", "R"]).contains("R\tgit@github.com:owner/r.git"));
    fs::write(shelf.join("catalogue.yaml"), "papers: [").unwrap();
    assert!(fish(&["-C", "project", "open", "on"]).is_empty());
}

#[test]
fn completion_uses_metadata_and_the_selected_papers_local_files() {
    let f = Fixture::new();
    fs::write(
        f.root().join("catalogue.yaml"),
        r#"
papers:
  graph:
    title: Graph Transformers
    methods: [GRIT]
    venue: ICML 2024
    citation: papers/a/citation.bib
    documents:
      - path: preprint.pdf
        arxiv: {id: "2305.17310", version: 2}
        html: {path: article.md, url: https://arxiv.org/html/2305.17310v2}
  other: {title: Other, methods: [GRIT], documents: [{path: other.pdf}]}
"#,
    )
    .unwrap();
    fs::write(
        f.root().join("article.md"),
        "## 3 Methods {#S3}\n```\n## 4 Skip\n```\n",
    )
    .unwrap();
    let fish = |args: &[&str]| completions(&f, "fish", args);
    assert_eq!(fish(&["list", "--method", "G"]).trim(), "GRIT");
    assert_eq!(fish(&["list", "--venue", "IC"]).trim(), "ICML 2024");
    assert_eq!(fish(&["open", "graph", "--arxiv", "2"]).trim(), "2");
    assert_eq!(
        fish(&["text", "graph", "--pdf", "p"]).trim(),
        "preprint.pdf"
    );
    assert!(fish(&["text", "GRIT", "--pdf", "p"]).is_empty());
    assert_eq!(
        fish(&["text", "graph", "--section", ""]).trim(),
        "3 Methods"
    );
    assert!(fish(&["text", "graph", "--tex", "--section", "3"]).is_empty());
    assert_eq!(
        fish(&["links", "graph", "--html", "--section", "3"]).trim(),
        "3 Methods"
    );
    let versions = fish(&["bib", "graph", "--version", ""]);
    assert!(!versions.is_empty());
    assert_eq!(versions, fish(&["bib", "graph", "--prefer", ""]));
}
