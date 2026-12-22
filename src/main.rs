//! Parse commands, resolve the active collection, and coordinate store changes and shelf refreshes.
use anyhow::{Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use clap_complete::{ArgValueCandidates, CompleteEnv, env::Shells};
use serde_yaml::Value;
mod add;
mod arxiv;
mod attach;
mod bib;
mod books;
mod catalogue;
mod check;
mod citations;
mod code;
mod complete;
mod dagstuhl;
mod documents;
mod doi;
mod edit;
mod findcode;
mod git;
mod graph;
mod html;
mod identity;
mod infer_ids;
mod lfs;
mod list;
mod locate;
mod maintenance;
mod merge;
mod mirror;
mod net;
mod openreview;
mod papers;
mod pdftext;
mod picker;
mod pmlr;
mod prune;
mod publish;
mod reading;
mod rename;
mod repository;
mod scholar;
mod search;
mod shelf;
mod show;
mod source;
mod status;
mod store;
mod submodule;
mod term;
mod tex;
mod update;
mod urls;
mod venues;
mod web;
use catalogue::{
    arxiv_id, atomic_write, counted, discover_root, flow, local, map, paper_id, save, select, seq,
    text, validate,
};
use git::{clean, collection_lock, run};
use net::{curl, curl_with, today, validate_pdf};
use shelf::ShelfCommit;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    version,
    about = "Keep papers, books and their code in a Git store, and a shelf of them for each project"
)]
struct Cli {
    /// Run as if pegma was started in DIR, like `git -C`: the store or shelf is
    /// found there or above, and relative paths are relative to it.
    #[arg(
        short = 'C',
        global = true,
        help_heading = "Global options",
        value_name = "DIR"
    )]
    directory: Option<PathBuf>,
    /// Override the store selected by the current collection or user config.
    #[arg(
        long,
        global = true,
        help_heading = "Global options",
        env = "PEGMA_STORE"
    )]
    store: Option<PathBuf>,
    /// Act on the whole store instead of the current shelf.
    #[arg(long, global = true, help_heading = "Global options")]
    in_store: bool,
    /// With no command, show offline status in a collection or help outside one.
    #[command(subcommand)]
    action: Option<Action>,
}
#[derive(Subcommand)]
enum StoreAction {
    /// Create the store in a directory (or adopt a collection) and make it the default.
    Init {
        #[arg(value_name = "DIRECTORY")]
        destination: PathBuf,
    },
    /// Print the store's path.
    Path,
}
#[derive(Subcommand)]
enum ShelfAction {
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
enum MethodAction {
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
enum Action {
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
fn command() -> clap::Command {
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

/// What a command does, which decides where it runs and what it locks and commits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    /// Reads where it runs: a shelf's view, or the store.
    Read,
    /// Previews a store change; from a shelf too, it reads the store.
    Preview,
    /// Changes the store, then refreshes the shelf it ran from.
    Change,
}
/// Every command's effect; no catch-all arm, so a new command must choose one.
fn effect(action: &Action) -> Effect {
    let change = |dry_run: bool| {
        if dry_run {
            Effect::Preview
        } else {
            Effect::Change
        }
    };
    match action {
        Action::Show { .. }
        | Action::InferIds
        | Action::List(_)
        | Action::Grep(_)
        | Action::Text(_)
        | Action::FindCode { .. }
        | Action::Open { .. }
        | Action::Where(_)
        | Action::Status { .. }
        | Action::Check { .. } => Effect::Read,
        Action::Graph(args) => {
            if args.relate {
                Effect::Change
            } else {
                Effect::Read
            }
        }
        Action::Add(args) => change(args.dry_run),
        Action::Attach(args) => change(args.dry_run),
        Action::Bib {
            upgrade,
            record,
            prefer,
            dry_run,
            ..
        } => {
            if *upgrade || *record || prefer.is_some() {
                change(*dry_run)
            } else {
                Effect::Read
            }
        }
        Action::Link { .. }
        | Action::Unlink { .. }
        | Action::Relate { .. }
        | Action::Unrelate { .. }
        | Action::Method(_)
        | Action::Edit { .. }
        | Action::Name { .. } => Effect::Change,
        Action::Venues { dry_run, .. }
        | Action::MigrateCodeIds { dry_run }
        | Action::MigratePaperDirectories { dry_run }
        | Action::MigratePaperIds { dry_run }
        | Action::Mv { dry_run, .. }
        | Action::Merge { dry_run, .. }
        | Action::Rm { dry_run, .. }
        | Action::Code { dry_run, .. }
        | Action::PrunePdfs { dry_run, .. }
        | Action::RenamePdfs { dry_run, .. }
        | Action::UpdatePapers { dry_run, .. }
        | Action::Sources { dry_run, .. } => change(*dry_run),
        Action::Shelf(_)
        | Action::Include { .. }
        | Action::Exclude { .. }
        | Action::Refresh { .. }
        | Action::Shelves { .. }
        | Action::Store(_)
        | Action::Commit { .. }
        | Action::Push { .. }
        | Action::Pull { .. }
        | Action::Completion { .. } => {
            unreachable!("shelf and store commands are handled in main")
        }
    }
}
fn load(root: &Path) -> Result<Value> {
    let c = store::load(root)?;
    validate(root, &c)?;
    Ok(c)
}
/// A rename or removal that shelf definitions must follow.
enum Follow {
    Nothing,
    Moved(String, String),
    /// The first paper was merged into the second.
    Merged(String, String),
    Removed(String),
}
impl Follow {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "only a rename, a merge or a removal that is not a dry run moves what a shelf follows"
    )]
    fn of(action: &Action) -> Self {
        match action {
            Action::Merge {
                keep,
                other,
                dry_run: false,
            } => Self::Merged(other.clone(), keep.clone()),
            Action::Rm {
                paper,
                dry_run: false,
                ..
            } => Self::Removed(paper.clone()),
            _ => Self::Nothing,
        }
    }
    fn apply(
        self,
        store_root: &Path,
        previous_repositories: &[String],
        after: &Value,
    ) -> Result<()> {
        let follow = |field, old: &str, new| shelf::follow(store_root, field, old, new);
        match self {
            Self::Moved(old, new) | Self::Merged(old, new)
                if after["papers"][old.as_str()].is_null()
                    && after["papers"][new.as_str()].is_mapping() =>
            {
                follow("papers", &old, Some(&new))
            }
            Self::Removed(paper) if after["papers"][paper.as_str()].is_null() => {
                follow("papers", &paper, None)?;
                for id in previous_repositories {
                    if after["repositories"][id.as_str()].is_null() {
                        follow("repositories", id, None)?;
                    }
                }
                Ok(())
            }
            Self::Nothing | Self::Moved(..) | Self::Merged(..) | Self::Removed(_) => Ok(()),
        }
    }
}

fn can_use_store(cli: &Cli, all_shelves: bool) -> bool {
    cli.in_store
        || all_shelves
        || matches!(
            cli.action,
            Some(
                Action::Store(StoreAction::Path)
                    | Action::Shelves { .. }
                    | Action::Push { .. }
                    | Action::Pull { .. }
            )
        )
}

fn invocation_directory(cli: &Cli, cwd: PathBuf, all_shelves: bool) -> Result<PathBuf> {
    let store_without_shelf = cli.in_store
        || all_shelves
        || matches!(
            cli.action,
            Some(Action::Store(StoreAction::Path) | Action::Shelves { .. } | Action::Push { .. })
        );
    let use_given_directory = matches!(
        cli.action,
        Some(
            Action::Store(StoreAction::Init { .. })
                | Action::Shelf(ShelfAction::Create { .. } | ShelfAction::Build { .. })
                | Action::Push { hook: true, .. }
                | Action::Completion { .. }
        )
    ) || (store_without_shelf && cli.store.is_some());
    if use_given_directory || discover_root(&cwd).is_ok() {
        return Ok(cwd);
    }
    use shelf::search::Search;
    match shelf::search::find(&cwd)? {
        Search::Unconfigured => Ok(cwd),
        Search::Missing(_) if can_use_store(cli, all_shelves) => Ok(cwd),
        Search::Missing(paths) => {
            let tried: Vec<_> = paths
                .iter()
                .map(|path| path.display().to_string())
                .collect();
            anyhow::bail!(
                "No shelf found from {}. Tried shelf_paths in order:\n  {}\nRun inside a shelf or pass -C <directory>.",
                cwd.display(),
                tried.join("\n  ")
            );
        }
        Search::Found(root) => {
            std::env::set_current_dir(&root)
                .with_context(|| format!("Cannot change to shelf {}", root.display()))?;
            Ok(root)
        }
    }
}

fn main() -> Result<()> {
    CompleteEnv::with_factory(command).complete();
    let cli = Cli::from_arg_matches(&command().get_matches()).unwrap_or_else(|e| e.exit());
    if let Some(dir) = &cli.directory {
        std::env::set_current_dir(dir)
            .with_context(|| format!("Cannot change to {}", dir.display()))?;
    }
    let all_shelves = matches!(
        cli.action,
        Some(
            Action::Refresh {
                all_shelves: true,
                ..
            } | Action::Pull {
                all_shelves: true,
                ..
            }
        )
    );
    let invocation = std::env::current_dir()?;
    let explicit = cli.store.as_ref().map(|path| invocation.join(path));
    let cwd = invocation_directory(&cli, invocation, all_shelves)?;
    let can_use_store = can_use_store(&cli, all_shelves);
    let action = match cli.action {
        Some(action) => action,
        None if discover_root(&cwd).is_ok() => Action::Status { offline: true },
        None => return Ok(command().print_help()?),
    };
    if let Action::Completion { shell } = &action {
        return complete::registration(shell);
    }
    let explicit = explicit.as_deref();
    if let Action::Bib {
        upgrade,
        record,
        from,
        dry_run,
        list_versions,
        version,
        prefer,
        ids,
        ..
    } = &action
    {
        anyhow::ensure!(
            !dry_run || *upgrade || *record || prefer.is_some(),
            "--dry-run requires --upgrade, --record or --prefer"
        );
        anyhow::ensure!(
            !dry_run || (!list_versions && version.is_none()),
            "--dry-run applies only to --upgrade, --record or --prefer"
        );
        anyhow::ensure!(
            from.is_none() || *upgrade || *record,
            "--from requires --upgrade or --record"
        );
        if version.is_some() || prefer.is_some() || *record {
            anyhow::ensure!(
                ids.len() == 1,
                "Citation version selection and pinning require exactly one paper ID"
            );
        }
    }
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the commands that need no collection; the rest fall through to the dispatch below"
    )]
    match &action {
        Action::Push {
            force,
            dry_run,
            hook: true,
        } => {
            return publish::push(&cwd, *force, *dry_run, true);
        }
        Action::Store(StoreAction::Init { destination }) => return store::store_init(destination),
        Action::Store(StoreAction::Path) => {
            let collection = discover_root(&cwd).ok();
            println!(
                "{}",
                store::locate(explicit, collection.as_deref())?.display()
            );
            return Ok(());
        }
        Action::Shelf(ShelfAction::Create {
            id,
            destination,
            from,
            dry_run,
        }) => {
            let source = from.as_ref().map(|path| path.canonicalize()).transpose()?;
            let enclosing = discover_root(&cwd).ok();
            let store = store::locate(explicit, source.as_deref().or(enclosing.as_deref()))?;
            return shelf::setup(
                &cwd,
                &store,
                id,
                destination.as_deref(),
                shelf::Setup::Create {
                    from: source.as_deref(),
                },
                *dry_run,
                &command_line(),
            );
        }
        Action::Shelf(ShelfAction::Build {
            id,
            destination,
            dry_run,
        }) => {
            let enclosing = discover_root(&cwd).ok();
            let store = store::locate(explicit, enclosing.as_deref())?;
            return shelf::setup(
                &cwd,
                &store,
                id,
                destination.as_deref(),
                shelf::Setup::Build,
                *dry_run,
                &command_line(),
            );
        }
        _ => {}
    }
    anyhow::ensure!(
        !all_shelves || !cli.in_store,
        "--all-shelves conflicts with --in-store; use --store <path> to select their store"
    );
    anyhow::ensure!(
        !cli.in_store || !matches!(action, Action::Refresh { .. }),
        "refresh updates local shelves; use `pegma refresh --all-shelves` to refresh the selected store's shelves"
    );
    if let Action::Pull {
        clone_from: Some(url),
        dry_run,
        ..
    } = &action
    {
        let destination = explicit.context("--clone-from requires --store")?;
        if store::clone_missing(destination, url, *dry_run)? {
            return Ok(());
        }
    }
    let in_store = cli.in_store
        || (all_shelves && explicit.is_some())
        || (can_use_store && discover_root(&cwd).is_err());
    let collection = store::Collection::resolve(explicit, in_store, &cwd)?;
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the shelf and publishing commands, which take their own locks and commits; the rest fall through to the store dispatch below"
    )]
    match action {
        Action::Shelf(ShelfAction::Mv { old, new, dry_run }) => {
            let store = collection.store();
            let current = collection.shelf();
            let _store_lock = collection_lock(store)?;
            let _shelf_lock = current.map(|s| collection_lock(&s.root)).transpose()?;
            let was_clean = git::changes(store)?.is_empty();
            let commit = current.map(|s| ShelfCommit::begin(&s.root)).transpose()?;
            shelf::rename(
                store,
                current.map(|s| s.root.as_path()),
                &old,
                &new,
                dry_run,
                &command_line(),
            )?;
            if !dry_run {
                commit_store(store, was_clean, current.map(|s| s.root.as_path()))?;
                if let Some(commit) = commit {
                    commit.finish(&command_line())?;
                }
            }
            return Ok(());
        }
        Action::Shelf(ShelfAction::Rm { id, dry_run }) => {
            let store = collection.store();
            let _store_lock = collection_lock(store)?;
            let was_clean = git::changes(store)?.is_empty();
            shelf::remove(
                store,
                collection.shelf().map(|shelf| shelf.root.as_path()),
                &id,
                dry_run,
            )?;
            if !dry_run {
                commit_store(
                    store,
                    was_clean,
                    collection.shelf().map(|s| s.root.as_path()),
                )?;
            }
            return Ok(());
        }
        Action::Include {
            ids,
            code,
            related,
            dry_run,
            targets,
        } if !targets.is_empty() => {
            let store = collection.store();
            let current = collection.shelf();
            let _store_lock = collection_lock(store)?;
            let _shelf_lock = current.map(|s| collection_lock(&s.root)).transpose()?;
            let was_clean = git::changes(store)?.is_empty();
            let commit = current.map(|s| ShelfCommit::begin(&s.root)).transpose()?;
            let targets = targets.resolve(store, None)?;
            let catalogue = load(store)?;
            // The picker offers papers some named shelf lacks.
            let memberships = targets
                .iter()
                .map(shelf::named::Target::papers)
                .collect::<Result<Vec<_>>>()?;
            let held: Vec<String> = map(&catalogue["papers"])?
                .keys()
                .filter_map(Value::as_str)
                .filter(|paper| memberships.iter().all(|m| m.iter().any(|p| p == paper)))
                .map(str::to_owned)
                .collect();
            let (papers, code) = match shelf::requested(&catalogue, &held, ids, code, related)? {
                shelf::Requested::Members(papers, code) => (papers, code),
                shelf::Requested::Cancelled(status) => std::process::exit(status),
            };
            shelf::named::include(
                store,
                &catalogue,
                &targets,
                &papers,
                &code,
                shelf::Code::Explicit,
                dry_run,
            )?;
            if dry_run {
                return Ok(());
            }
            commit_store(store, was_clean, current.map(|s| s.root.as_path()))?;
            if let Some(current) = current
                && targets
                    .iter()
                    .any(|t| Some(t.id()) == current.id().ok().as_deref())
            {
                current.refresh()?;
            }
            if let Some(commit) = commit {
                commit.finish(&command_line())?;
            }
            return Ok(());
        }
        Action::Include {
            ids,
            code,
            related,
            dry_run,
            targets: _,
        } => {
            let shelf = collection.require_shelf()?;
            let _store_lock = collection_lock(&shelf.store)?;
            let _lock = collection_lock(&shelf.root)?;
            let was_clean = git::changes(&shelf.store)?.is_empty();
            let commit = ShelfCommit::begin(&shelf.root)?;
            let status = shelf.include(ids, code, related, dry_run)?;
            if status != 0 {
                std::process::exit(status);
            }
            if dry_run {
                return Ok(());
            }
            commit_store(&shelf.store, was_clean, Some(&shelf.root))?;
            shelf.refresh()?;
            return commit.finish(&command_line());
        }
        Action::Exclude { ids, code, dry_run } => {
            let shelf = collection.require_shelf()?;
            anyhow::ensure!(
                !ids.is_empty() || !code.is_empty(),
                "Name papers, or repositories with --code"
            );
            let _store_lock = collection_lock(&shelf.store)?;
            let _lock = collection_lock(&shelf.root)?;
            let was_clean = git::changes(&shelf.store)?.is_empty();
            let commit = ShelfCommit::begin(&shelf.root)?;
            shelf.exclude(ids, code, dry_run)?;
            if dry_run {
                return Ok(());
            }
            commit_store(&shelf.store, was_clean, Some(&shelf.root))?;
            shelf.refresh()?;
            return commit.finish(&command_line());
        }
        Action::Refresh {
            all_shelves,
            dry_run,
            force,
        } => {
            let opts = shelf::Refresh {
                dry_run,
                force,
                quiet: false,
            };
            if all_shelves {
                return maintenance::refresh_all(&collection, &opts, &command_line());
            }
            let shelf = collection.require_shelf()?;
            maintenance::refresh_current(shelf, &opts, &command_line())?;
            if !dry_run {
                store_notice(&shelf.store)?;
            }
            return Ok(());
        }
        Action::Pull {
            all_shelves,
            dry_run,
            ..
        } => {
            return maintenance::pull(&collection, all_shelves, dry_run, &command_line());
        }
        Action::Commit { message } => {
            let root = collection.root();
            let _lock = collection_lock(root)?;
            return publish::commit(root, collection.shelf(), &message);
        }
        Action::Push { force, dry_run, .. } => {
            return publish::push(collection.store(), force, dry_run, false);
        }
        Action::Shelves { id, graph } => {
            if let Some(graph) = graph {
                return shelf::graph(collection.store(), id.as_deref(), graph);
            }
            let current = collection.shelf().map(|s| s.root.as_path());
            return shelf::where_(collection.store(), current, id.as_deref());
        }
        _ => {}
    }
    let effect = effect(&action);
    let shelf = collection.shelf();
    let store = collection.store();
    // Store changes and their previews run on the store; the rest where invoked.
    let root = match effect {
        Effect::Read => collection.root(),
        Effect::Preview | Effect::Change => store,
    };
    let _locks = match effect {
        Effect::Change => Some((
            collection_lock(store)?,
            shelf.map(|p| collection_lock(&p.root)).transpose()?,
        )),
        Effect::Read | Effect::Preview => None,
    };
    if effect == Effect::Change {
        publish::guard(store, false)?;
    }
    // Named shelves are checked before the command runs, so a mistyped one costs nothing.
    let targets = if let Action::Add(args) = &action
        && !args.targets.is_empty()
    {
        let current = shelf.map(shelf::Shelf::id).transpose()?;
        args.targets.resolve(store, current.as_deref())?
    } else {
        Vec::new()
    };
    // Pegma commits its changes to the store and the shelf, unless they have others.
    let store_was_clean = effect == Effect::Change && git::changes(store)?.is_empty();
    let shelf_commit = match (shelf, effect) {
        (Some(shelf), Effect::Change) => Some(ShelfCommit::begin(&shelf.root)?),
        _ => None,
    };
    if let Some(shelf) = shelf
        && matches!(action, Action::Status { .. } | Action::Check { .. })
    {
        if shelf.stale()? {
            println!(
                "This shelf's catalogue differs from the store {}; run `pegma refresh`",
                store.display()
            );
        }
        store_notice(store)?;
    }
    let mut c = load(root).map_err(|error| {
        if effect == Effect::Read
            && shelf.is_some()
            && error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|cause| cause.kind() == std::io::ErrorKind::NotFound)
        {
            error.context(
                "A shelf file is missing. Run `pegma refresh` to restore the shelf from its store",
            )
        } else {
            error
        }
    })?;
    let mut follow = Follow::of(&action);
    let previous_repositories: Vec<String> = if matches!(follow, Follow::Removed(_)) {
        map(&c["repositories"])?
            .keys()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    } else {
        Vec::new()
    };
    let (added, complete) = if let Action::UpdatePapers { dry_run, ids } = action {
        let ids = update::selection(&c, shelf, ids)?;
        (
            add::Added::default(),
            update::run(root, &mut c, dry_run, ids)?,
        )
    } else {
        (dispatch(root, store, &mut c, action, &mut follow)?, true)
    };
    if effect == Effect::Change {
        follow.apply(store, &previous_repositories, &c)?;
        if let Some(shelf) = shelf {
            shelf.include_added(&c, &added.papers, &added.repositories)?;
        }
        shelf::named::include(
            store,
            &c,
            &targets,
            &added.papers,
            &added.repositories,
            shelf::Code::Implicit,
            false,
        )?;
        // Commit first: a shelf copies only what the store has committed.
        commit_store(store, store_was_clean, shelf.map(|p| p.root.as_path()))?;
        if let Some(shelf) = shelf {
            shelf.refresh()?;
        }
    }
    if effect == Effect::Preview {
        shelf::named::include(
            store,
            &c,
            &targets,
            &added.papers,
            &added.repositories,
            shelf::Code::Implicit,
            true,
        )?;
    }
    if let Some(commit) = shelf_commit {
        commit.finish(&command_line())?;
    }
    anyhow::ensure!(
        complete,
        "Some paper sources could not be checked or updated"
    );
    Ok(())
}

/// The command line, which names the commits Pegma makes.
fn command_line() -> String {
    let command: Vec<String> = std::env::args().skip(1).collect();
    format!("pegma {}", command.join(" "))
}
/// Commit what a command changed in the store, which Pegma manages, with the
/// command as the message; if the store already had other changes, leave all.
fn commit_store(store: &Path, was_clean: bool, shelf: Option<&Path>) -> Result<()> {
    if !was_clean {
        if !git::changes(store)?.is_empty() {
            println!(
                "The store {} had uncommitted changes before this command, so its changes are left uncommitted too.",
                store.display()
            );
        }
        return Ok(());
    }
    let mut message = command_line();
    if let Some(name) = shelf.and_then(Path::file_name) {
        message.push_str(&format!(
            "\n\nRun from the shelf {}.",
            name.to_string_lossy()
        ));
    }
    if git::commit_all(store, &message)? {
        println!("Committed in the store {} (not pushed).", store.display());
    }
    Ok(())
}
/// Say when the store has changes that are not committed, so not yet pushed.
fn store_notice(store: &Path) -> Result<()> {
    let n = git::changes(store)?.len();
    if n > 0 {
        println!(
            "The store {} has {n} uncommitted change(s); review and commit them there.",
            store.display()
        );
    }
    Ok(())
}

/// Run a command on the collection at `root`; `store` holds the code submodules
/// (it is `root` itself unless `root` is a shelf). Returns what `add` added.
fn dispatch(
    root: &Path,
    store: &Path,
    c: &mut Value,
    action: Action,
    follow: &mut Follow,
) -> Result<add::Added> {
    match action {
        Action::InferIds => infer_ids::report(root, c)?,
        Action::MigratePaperIds { dry_run } => edit::migrate_paper_ids(root, c, dry_run)?,
        Action::MigratePaperDirectories { dry_run } => {
            edit::migrate_paper_directories(root, c, dry_run)?
        }
        Action::MigrateCodeIds { dry_run } => {
            shelf::definitions::migrate_code_ids(root, c, dry_run)?
        }
        Action::Show {
            term,
            json,
            full,
            id_only,
            relative,
        } => {
            let (status, id) = if id_only {
                locate::resolve_id(c, term.as_deref())?
            } else {
                locate::resolve(c, term.as_deref())?
            };
            let Some(id) = id.filter(|_| status == 0) else {
                std::process::exit(status);
            };
            if id_only {
                println!("{id}");
            } else if json {
                let mut record = locate::record(root, c, &id, relative)?;
                let history = citations::History::load(root, &c["papers"][&id])?;
                record["citations"] = serde_json::from_slice(&history.render()?)?;
                println!("{}", serde_json::to_string_pretty(&record)?);
            } else {
                let detail = if full {
                    show::Detail::Full
                } else {
                    show::Detail::Compact
                };
                print!("{}", show::render(root, store, c, &id, detail)?);
            }
        }
        Action::List(args) => print!("{}", list::list(root, c, args, term::Layout::stdout())?),
        Action::Grep(args) => {
            let status = search::grep(root, store, c, args, term::Layout::stdout())?;
            if status != 0 {
                std::process::exit(status);
            }
        }
        Action::Text(args) => {
            let status = reading::text_command(root, store, c, args)?;
            if status != 0 {
                std::process::exit(status);
            }
        }
        Action::Add(args) => return add::add(root, c, *args),
        Action::Attach(args) => attach::attach(root, c, args)?,
        Action::Bib {
            record: true,
            dry_run,
            from,
            ids,
            ..
        } => bib::record_version(
            root,
            c,
            &ids[0],
            from.as_deref().context("--record requires --from")?,
            dry_run,
        )?,
        Action::Bib {
            list_versions: true,
            ids,
            ..
        } => citations::list(root, c, ids)?,
        Action::Bib {
            prefer: Some(version),
            dry_run,
            ids,
            ..
        } => citations::prefer(root, c, &ids[0], &version, dry_run)?,
        Action::Bib {
            upgrade: false,
            version: Some(version),
            ids,
            ..
        } => print!("{}", bib::export_version(root, c, ids, &version)?),
        Action::Bib {
            upgrade: false,
            ids,
            ..
        } => print!("{}", bib::export(root, c, ids)?),
        Action::Bib {
            upgrade: true,
            dry_run,
            from,
            ids,
            ..
        } => bib::upgrade(root, c, dry_run, from, ids)?,
        Action::FindCode { ids } => findcode::find_code(root, c, ids)?,
        Action::Open { term, what } => {
            let status = picker::open(root, c, term, what)?;
            if status != 0 {
                std::process::exit(status);
            }
        }
        Action::Where(args) => {
            let status = locate::where_(root, c, args)?;
            if status != 0 {
                std::process::exit(status);
            }
        }
        Action::Status { offline } => status::status(root, c, offline, store)?,
        Action::Graph(args) => graph::graph(root, c, args)?,
        Action::Check { strict } => {
            shelf::definitions::check(store, &load(store)?)?;
            let warnings = check::warnings(root, c)?;
            for warning in &warnings {
                println!("warning: {warning}");
            }
            println!(
                "Catalogue valid: {}, {}; {}",
                counted(map(&c["papers"])?.len(), "paper", "papers"),
                counted(map(&c["repositories"])?.len(), "repository", "repositories"),
                counted(warnings.len(), "warning", "warnings")
            );
            if strict && !warnings.is_empty() {
                std::process::exit(1);
            }
        }
        Action::Venues { dry_run, ids } => venues::venues(root, c, dry_run, ids)?,
        Action::Link {
            paper,
            repository,
            role,
        } => edit::link(root, c, &paper, &repository, role)?,
        Action::Unlink { paper, repository } => edit::unlink(root, c, &paper, &repository)?,
        Action::Relate {
            paper,
            others,
            both,
        } => edit::relate(root, c, &paper, &others, both)?,
        Action::Unrelate { paper, others } => edit::unrelate(root, c, &paper, &others)?,
        Action::Method(MethodAction::Add { paper, names }) => {
            edit::add_methods(root, c, &paper, &names)?
        }
        Action::Edit { paper } => edit::edit(root, c, &paper)?,
        Action::Name { ids } => edit::name(root, c, &ids)?,
        Action::Merge {
            keep,
            other,
            dry_run,
        } => merge::merge(root, c, &keep, &other, dry_run)?,
        Action::Rm {
            paper,
            code,
            dry_run,
        } => edit::rm(root, c, &paper, code, dry_run)?,
        Action::PrunePdfs { dry_run, ids } => prune::prune_pdfs(root, c, dry_run, ids)?,
        Action::RenamePdfs { dry_run, ids } => rename::rename_pdfs(root, c, dry_run, ids)?,
        Action::Code { dry_run, ids } => code::update_code(root, c, dry_run, ids)?,
        Action::Sources { dry_run, ids } => source::backfill(root, c, dry_run, ids)?,
        Action::Mv {
            old,
            keep_directory,
            dry_run,
        } => {
            let new = edit::infer_move(root, c, &old, keep_directory, dry_run)?;
            if !dry_run && new != old {
                *follow = Follow::Moved(old, new);
            }
        }
        Action::Shelf(_)
        | Action::Include { .. }
        | Action::Exclude { .. }
        | Action::Refresh { .. }
        | Action::Shelves { .. }
        | Action::Store(_)
        | Action::Commit { .. }
        | Action::Push { .. }
        | Action::Pull { .. }
        | Action::Completion { .. }
        | Action::UpdatePapers { .. } => {
            unreachable!("shelf and store commands are handled in main")
        }
    }
    Ok(add::Added::default())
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
