//! Define the command hierarchy, grouped help and completion candidates.
use crate::{add, attach, complete, graph, list, locate, reading, repository, search, shelf};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::{ArgValueCandidates, env::Shells};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    version,
    about = "Keep papers, books and their code in a Git store, and a shelf of them for each project"
)]
pub(super) struct Cli {
    /// Run as if pegma was started in DIR, like `git -C`: the store or shelf is
    /// found there or above, and relative paths are relative to it.
    #[arg(
        short = 'C',
        global = true,
        help_heading = "Global options",
        value_name = "DIR"
    )]
    pub(super) directory: Option<PathBuf>,
    /// Override the store selected by the current collection or user config.
    #[arg(
        long,
        global = true,
        help_heading = "Global options",
        env = "PEGMA_STORE"
    )]
    pub(super) store: Option<PathBuf>,
    /// Act on the whole store instead of the current shelf.
    #[arg(long, global = true, help_heading = "Global options")]
    pub(super) in_store: bool,
    /// With no command, show offline status in a collection or help outside one.
    #[command(subcommand)]
    pub(super) action: Option<Action>,
}
#[derive(Subcommand)]
pub(super) enum StoreAction {
    /// Create the store in a directory (or adopt a collection) and make it the default.
    Init {
        #[arg(value_name = "DIRECTORY")]
        destination: PathBuf,
    },
    /// Print the store's path.
    Path,
}
#[derive(Subcommand)]
pub(super) enum ShelfAction {
    /// Create a shelf definition and build its local shelf.
    Create {
        /// ID for the new shelf.
        id: String,
        /// New or empty directory. Defaults to the shelf ID.
        #[arg(value_name = "DIRECTORY", value_hint = clap::ValueHint::DirPath)]
        destination: Option<PathBuf>,
        /// Start with the same selection as this local shelf.
        #[arg(long, value_name = "SHELF", value_hint = clap::ValueHint::DirPath)]
        from: Option<PathBuf>,
        /// Preview creation without writing files or commits.
        #[arg(long)]
        dry_run: bool,
    },
    /// Build a local shelf from an existing definition.
    Build {
        /// Shelf ID in the store.
        #[arg(add = ArgValueCandidates::new(complete::shelves))]
        id: String,
        /// New or empty directory. Defaults to the shelf ID.
        #[arg(value_name = "DIRECTORY", value_hint = clap::ValueHint::DirPath)]
        destination: Option<PathBuf>,
        /// Preview the build without writing files or commits.
        #[arg(long)]
        dry_run: bool,
    },
    /// Rename a shelf and update its registered local shelves.
    Mv {
        /// The shelf's ID.
        #[arg(add = ArgValueCandidates::new(complete::shelves))]
        old: String,
        /// Its new ID.
        new: String,
        /// Preview the rename without writing files or commits.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a shelf definition with no local shelf on this machine.
    Rm {
        /// The shelf's ID.
        #[arg(add = ArgValueCandidates::new(complete::shelves))]
        id: String,
        /// Preview the removal without writing files or commits.
        #[arg(long)]
        dry_run: bool,
    },
}
#[derive(Subcommand)]
pub(super) enum MethodAction {
    /// Add one or more method names to an existing paper.
    Add {
        /// Paper ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        paper: String,
        /// Method names. Quote names that contain spaces.
        #[arg(required = true)]
        names: Vec<String>,
    },
}
#[derive(Subcommand)]
pub(super) enum Action {
    /// Report how existing paper IDs compare with IDs inferred at import.
    InferIds,
    /// Migrate paper IDs, paths, and shelf selections to the title-based rule.
    MigratePaperIds {
        /// Preview the migration without changing the store.
        #[arg(long)]
        dry_run: bool,
    },
    /// Align paper directory names with their catalogue IDs.
    MigratePaperDirectories {
        /// Preview directory and link changes.
        #[arg(long)]
        dry_run: bool,
    },
    /// Migrate existing GitHub repository IDs to the owner_repository format.
    MigrateCodeIds {
        /// Preview the ID and shelf changes.
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage shelves.
    #[command(subcommand)]
    Shelf(ShelfAction),
    /// Add store papers (with their code) to this shelf, or to the shelves named; no
    /// IDs opens a picker.
    Include {
        /// Paper IDs in the store.
        #[arg(add = ArgValueCandidates::new(complete::store_papers))]
        ids: Vec<String>,
        /// Also include a repository not linked to any included paper; repeatable.
        #[arg(long, value_name = "REPOSITORY", add = ArgValueCandidates::new(complete::store_repositories))]
        code: Vec<String>,
        /// Also include each paper's related papers.
        #[arg(long)]
        related: bool,
        /// Preview membership changes without writing files or commits.
        #[arg(long)]
        dry_run: bool,
        /// Shelves to include in instead of the shelf it runs in.
        #[command(flatten)]
        targets: shelf::named::Targets,
    },
    /// Remove papers or repositories from this shelf; the store keeps them.
    Exclude {
        /// Paper IDs on this shelf.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
        /// Repository to exclude; repeatable.
        #[arg(long, value_name = "REPOSITORY", add = ArgValueCandidates::new(complete::repositories))]
        code: Vec<String>,
        /// Preview membership changes without writing files or commits.
        #[arg(long)]
        dry_run: bool,
    },
    /// Rebuild shelf files from the local store.
    Refresh {
        /// Refresh every registered local shelf of the selected store.
        #[arg(long)]
        all_shelves: bool,
        /// Report the changes without making them.
        #[arg(long)]
        dry_run: bool,
        /// Regenerate catalogue.yaml even if it was edited by hand.
        #[arg(long)]
        force: bool,
    },
    /// List shelves, or those that include a paper or repository.
    Shelves {
        /// A paper or repository ID.
        #[arg(add = ArgValueCandidates::new(complete::store_papers))]
        id: Option<String>,
        /// Export an offline DOT graph of memberships, shelf overlap, or work co-membership.
        #[arg(long, value_enum)]
        graph: Option<shelf::Graph>,
    },
    /// Manage the store.
    #[command(subcommand)]
    Store(StoreAction),
    /// Commit your own changes in this shelf or store, after
    /// checking them.
    Commit {
        /// The commit message.
        #[arg(short, long)]
        message: String,
    },
    /// Fast-forward the store, then refresh the selected local shelves.
    Pull {
        /// Refresh every registered local shelf of the selected store.
        #[arg(long)]
        all_shelves: bool,
        /// Clone from this URL if the explicit --store destination is missing or empty.
        #[arg(long, requires = "all_shelves", value_name = "URL")]
        clone_from: Option<String>,
        /// List the actions without fetching or writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Push the store to its Git upstream.
    Push {
        /// Push commits Pegma did not make too.
        #[arg(long)]
        force: bool,
        /// Run the checks without pushing.
        #[arg(long)]
        dry_run: bool,
        /// Check only this repository, for Git's pre-push hook.
        #[arg(long, hide = true)]
        hook: bool,
    },
    /// Show a paper's metadata, documents, and linked code repositories.
    Show {
        /// Paper ID, method name, or text matching one paper; omitted opens the picker.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        term: Option<String>,
        /// Print everything as JSON, with the paper's paths resolved.
        #[arg(long, group = "show_format")]
        json: bool,
        /// Print details, including paths, sources and the abstract.
        #[arg(long, group = "show_format")]
        full: bool,
        /// Print only the resolved or selected paper ID.
        #[arg(long = "id", group = "show_format")]
        id_only: bool,
        /// With --json, print paths relative to the collection root.
        #[arg(long, requires = "json")]
        relative: bool,
    },
    /// List papers, filtered by text, methods, relationships, code and documents.
    List(list::List),
    /// Search abstracts and saved web pages, with options for TeX sources, HTML, PDFs and code.
    Grep(search::Grep),
    /// Print a paper's text, from its arXiv HTML, else its TeX, else its PDF.
    Text(reading::Text),
    /// Add a paper, book, web page, or GitHub repository to the collection.
    Add(Box<add::Add>),
    /// Add a document or GitHub repository to an existing paper.
    Attach(attach::Attach),
    /// Print citations as one bibliography, or upgrade arXiv citations to venue records.
    Bib {
        /// Add the published citation and prefer it, preserving all previous versions.
        #[arg(long)]
        upgrade: bool,
        /// Retain a citation from --from without changing the preferred citation (one paper).
        #[arg(long, requires = "from", conflicts_with_all = ["upgrade", "list_versions", "version", "prefer"])]
        record: bool,
        /// With --upgrade, --record or --prefer: preview changes without writing files.
        #[arg(long)]
        dry_run: bool,
        /// List retained citation versions and their source URLs.
        #[arg(long, conflicts_with_all = ["upgrade", "version", "prefer"])]
        list_versions: bool,
        /// Export one version with a version-specific cite key.
        #[arg(long, conflicts_with_all = ["upgrade", "prefer"])]
        version: Option<String>,
        /// Prefer an existing citation version, preserving the current cite key (one paper).
        #[arg(long, conflicts_with_all = ["upgrade"])]
        prefer: Option<String>,
        /// Citation source URL; --record also accepts versioned arXiv URLs (one paper).
        #[arg(long)]
        from: Option<String>,
        /// Paper IDs; omitted means all papers.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Suggest GitHub repositories mentioned in abstracts and TeX sources, offline.
    FindCode {
        /// Paper IDs; omitted means papers without linked code.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Open a paper's PDF, its code in $VISUAL, or its pages in the browser.
    Open {
        /// Paper ID, method name, or text naming papers; omitted opens the picker.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        term: Option<String>,
        #[command(flatten)]
        what: locate::What,
    },
    /// Print where a paper is: its directory and code, or its PDFs or web pages.
    Where(locate::Where),
    /// Summarize pending work, including upstream code, citations and warnings.
    Status {
        /// Skip upstream Git checks.
        #[arg(long)]
        offline: bool,
    },
    /// Show citations between collection papers and frequently cited missing papers.
    Graph(graph::Graph),
    /// Validate the catalogue, then warn about citations and stray files, offline.
    Check {
        /// Exit with status 1 when there are warnings.
        #[arg(long)]
        strict: bool,
    },
    /// Find published versions of arXiv papers and record their DOIs.
    Venues {
        /// Report findings without changing catalogue.yaml.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs; omitted means papers without a published PDF.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Link a paper to a registered repository.
    Link {
        /// Paper ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        paper: String,
        /// Repository ID.
        #[arg(add = ArgValueCandidates::new(complete::repositories))]
        repository: String,
        /// Relationship (new links default to reference).
        #[arg(long, value_enum)]
        role: Option<repository::Role>,
    },
    /// Remove a paper's link to a repository; the repository stays registered.
    Unlink {
        /// Paper ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        paper: String,
        /// Repository ID.
        #[arg(add = ArgValueCandidates::new(complete::repositories))]
        repository: String,
    },
    /// Add papers to a paper's related list.
    Relate {
        /// Paper ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        paper: String,
        /// Related paper IDs.
        #[arg(required = true, add = ArgValueCandidates::new(complete::papers))]
        others: Vec<String>,
        /// Also add the reverse relationships.
        #[arg(long)]
        both: bool,
    },
    /// Remove relationships between papers, in both directions.
    Unrelate {
        /// Paper ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        paper: String,
        /// Paper IDs to unrelate from it.
        #[arg(required = true, add = ArgValueCandidates::new(complete::papers))]
        others: Vec<String>,
    },
    /// Manage a paper's method names.
    #[command(subcommand)]
    Method(MethodAction),
    /// Edit a paper's catalogue record in $VISUAL or $EDITOR, validated before saving.
    Edit {
        /// Paper ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        paper: String,
    },
    /// Recompute a paper's ID from its metadata and update its directory and catalogue paths.
    Mv {
        /// The paper's ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        old: String,
        /// Keep the paper's directory and file paths.
        #[arg(long)]
        keep_directory: bool,
        /// Preview the rename without changing files.
        #[arg(long)]
        dry_run: bool,
    },
    /// Keep provisional IDs, which Pegma chose, as they are; `mv` renames one instead.
    Name {
        /// Paper IDs.
        #[arg(required = true, add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Merge a paper catalogued twice into one: files, documents, sources and links.
    Merge {
        /// The paper that stays, with its ID and title.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        keep: String,
        /// The duplicate, merged into it and removed.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        other: String,
        /// Preview the merge without changing files.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a paper, its directory and references to it.
    Rm {
        /// Paper ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        paper: String,
        /// Also remove repositories that no other paper links.
        #[arg(long)]
        code: bool,
        /// Preview the removal without changing files.
        #[arg(long)]
        dry_run: bool,
    },
    /// Move the store's code to upstream default branches, commit, and refresh the shelf.
    Code {
        /// Report the updates without making them.
        #[arg(long)]
        dry_run: bool,
        /// Repository IDs; omitted means all repositories.
        #[arg(add = ArgValueCandidates::new(complete::repositories))]
        ids: Vec<String>,
    },
    /// Remove older arXiv PDFs when a newer revision is already local, offline.
    PrunePdfs {
        /// Preview removals and link updates without writing files.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs; omitted means all papers.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Rename catalogued PDFs and update their catalogue records, offline.
    RenamePdfs {
        /// Preview all path and metadata changes without writing files.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs; omitted means all papers.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Check arXiv and OpenReview for missing or newer PDFs.
    UpdatePapers {
        /// Check for updates without downloading PDFs or changing the catalogue.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs. Omit to check the current shelf or the whole store.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Download missing TeX sources and arXiv HTML for catalogued arXiv PDFs.
    Sources {
        /// Report the missing sources without downloading them.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs; omitted means all papers.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Print the shell script that enables completion, e.g.
    /// `pegma completion fish > ~/.config/fish/completions/pegma.fish`.
    Completion {
        /// The shell.
        #[arg(value_parser = clap::builder::PossibleValuesParser::new(Shells::builtins().names()))]
        shell: String,
    },
}

/// The top-level help lists commands under these headings, in this order.
const GROUPS: [(&str, &[&str]); 7] = [
    (
        "Reading",
        &[
            "show", "text", "list", "open", "where", "grep", "graph", "bib",
        ],
    ),
    ("Adding", &["add", "attach", "find-code"]),
    (
        "Editing",
        &[
            "edit",
            "method",
            "link",
            "unlink",
            "relate",
            "unrelate",
            "mv",
            "name",
            "infer-ids",
            "migrate-code-ids",
            "migrate-paper-directories",
            "migrate-paper-ids",
            "merge",
            "rm",
        ],
    ),
    (
        "Keeping up to date",
        &[
            "status",
            "check",
            "update-papers",
            "venues",
            "sources",
            "code",
            "prune-pdfs",
            "rename-pdfs",
        ],
    ),
    (
        "Shelves",
        &["include", "exclude", "refresh", "shelves", "shelf"],
    ),
    ("Saving", &["commit", "pull", "push"]),
    ("Setup", &["store", "completion", "help"]),
];
/// The command line, with the top-level commands grouped by `GROUPS`.
pub(super) fn command() -> clap::Command {
    let mut cmd = Cli::command();
    cmd.build();
    let styles = cmd.get_styles();
    let (header, literal) = (*styles.get_header(), *styles.get_literal());
    let width = cmd
        .get_subcommands()
        .map(|sub| sub.get_name().len())
        .max()
        .unwrap_or(0);
    let mut groups = String::new();
    for (heading, names) in GROUPS {
        groups.push_str(&format!("{header}{heading}:{header:#}\n"));
        for name in names {
            let about = cmd
                .find_subcommand(name)
                .and_then(clap::Command::get_about)
                .map(ToString::to_string)
                .unwrap_or_default();
            groups.push_str(&format!("  {literal}{name:width$}{literal:#}  {about}\n"));
        }
        groups.push('\n');
    }
    cmd.help_template(format!(
        "{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n{groups}{header}Options:{header:#}\n{{options}}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readme_examples_match_the_cli() {
        let readme = include_str!("../README.md").replace("\\\n", " ");
        for line in readme.lines().filter(|line| line.starts_with("pegma ")) {
            let words = shlex::split(line).unwrap_or_else(|| panic!("Unbalanced quotes in {line}"));
            let args = words
                .iter()
                .take_while(|word| !matches!(word.as_str(), "|" | ">"));
            Cli::try_parse_from(args).unwrap_or_else(|error| panic!("{line}\n{error}"));
        }
    }

    #[test]
    fn the_help_groups_every_command_once() {
        let mut cmd = Cli::command();
        cmd.build();
        let mut grouped: Vec<&str> = GROUPS
            .iter()
            .flat_map(|(_, names)| *names)
            .copied()
            .collect();
        grouped.sort_unstable();
        let mut commands: Vec<&str> = cmd.get_subcommands().map(clap::Command::get_name).collect();
        commands.sort_unstable();
        assert_eq!(grouped, commands);
    }
}
