//! Define the command hierarchy, grouped help and completion candidates.
use crate::{add, attach, complete, graph, list, locate, reading, search, shelf};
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
        value_hint = clap::ValueHint::DirPath,
        value_name = "DIR"
    )]
    pub(super) directory: Option<PathBuf>,
    /// Override the store selected by the current collection or user config.
    #[arg(
        long,
        global = true,
        help_heading = "Global options",
        value_hint = clap::ValueHint::DirPath,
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
    #[command(after_long_help = "Examples:\n  pegma store init ~/Documents/bookstore")]
    Init {
        #[arg(value_name = "DIRECTORY", value_hint = clap::ValueHint::DirPath)]
        destination: PathBuf,
    },
    /// Print the store's path.
    #[command(after_long_help = "Examples:\n  pegma store path")]
    Path,
}
#[derive(Subcommand)]
pub(super) enum ShelfAction {
    /// Create a shelf definition and build its local shelf.
    #[command(after_long_help = "Examples:\n  pegma shelf create graph-study")]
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
    ///
    /// Use this on another machine after cloning the store. Only the local checkout is
    /// created. The definition already exists in the store.
    #[command(
        after_long_help = "Examples:\n  pegma shelf build graph-study ./bibliotheque --dry-run"
    )]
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
    #[command(
        after_long_help = "Examples:\n  pegma shelf mv graph-study graph-transformers --dry-run"
    )]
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
    #[command(after_long_help = "Examples:\n  pegma shelf rm scratch --dry-run")]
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
    #[command(after_long_help = "Examples:\n  pegma method add ma2023_graph_inductive_biases GRIT")]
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
    #[command(after_long_help = "Examples:\n  pegma infer-ids")]
    InferIds,
    /// Migrate paper IDs, paths, and shelf selections to the title-based rule.
    #[command(after_long_help = "Examples:\n  pegma migrate-paper-ids --dry-run")]
    MigratePaperIds {
        /// Preview the migration without changing the store.
        #[arg(long)]
        dry_run: bool,
    },
    /// Align paper directory names with their catalogue IDs.
    #[command(after_long_help = "Examples:\n  pegma migrate-paper-directories --dry-run")]
    MigratePaperDirectories {
        /// Preview directory and link changes.
        #[arg(long)]
        dry_run: bool,
    },
    /// Migrate existing GitHub repository IDs to the owner_repository format.
    #[command(after_long_help = "Examples:\n  pegma migrate-code-ids --dry-run")]
    MigrateCodeIds {
        /// Preview the ID and shelf changes.
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage optional systemd user checks for a store.
    #[command(subcommand)]
    Schedule(crate::schedule::Action),
    /// Manage shelves.
    #[command(subcommand)]
    Shelf(ShelfAction),
    /// Add store papers (with their code) to this shelf, or to the shelves named; no
    /// IDs opens a picker.
    ///
    /// Membership is recorded in the store. Linked code follows the selected papers. Omit
    /// IDs in a terminal to choose papers interactively.
    #[command(
        after_long_help = "Examples:\n  pegma include --related grit\n  pegma include grit --shelf graph-study"
    )]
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
    ///
    /// Use this to change shelf membership. Removing a work from the store with pegma rm
    /// affects every shelf.
    #[command(after_long_help = "Examples:\n  pegma exclude grass --dry-run")]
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
    ///
    /// This copies committed files from the local store. Local edits to generated copies can
    /// be overwritten. Use pegma pull to fetch upstream changes first.
    #[command(after_long_help = "Examples:\n  pegma refresh --all-shelves --dry-run")]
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
    #[command(
        after_long_help = "Examples:\n  pegma shelves grit\n  pegma shelves --graph memberships"
    )]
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
    #[command(after_long_help = "Examples:\n  pegma commit -m \"Update the shelf README\"")]
    Commit {
        /// The commit message.
        #[arg(short, long)]
        message: String,
    },
    /// Fast-forward the store, then refresh the selected local shelves.
    ///
    /// Only the store has an upstream. Pull refuses diverged history or uncommitted changes.
    /// To rebuild from the local store without fetching, use pegma refresh.
    #[command(after_long_help = "Examples:\n  pegma pull --all-shelves --dry-run")]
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
    ///
    /// From a shelf this publishes the store. Check the commits with --dry-run before
    /// publishing.
    #[command(after_long_help = "Examples:\n  pegma push --dry-run")]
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
    ///
    /// Omit the term in a terminal to pick a paper. An exact ID takes precedence over a
    /// method name or a unique text match. The summary includes browser links and cached
    /// citation counts. Only --metrics can contact Semantic Scholar.
    #[command(
        after_long_help = "Examples:\n  pegma show pearl --full\n  pegma show grit --full --metrics\n  pegma show pearl --json --relative"
    )]
    Show {
        /// Paper ID, method name, or text matching one paper; omitted opens the picker.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        term: Option<String>,
        /// Print the full record as JSON, including resolved paths and labelled URLs.
        #[arg(long, group = "show_format")]
        json: bool,
        /// Show all authors, absolute paths, browser and download links, related papers and the abstract.
        #[arg(long, group = "show_format")]
        full: bool,
        /// Print only the resolved or selected paper ID.
        #[arg(long = "id", group = "show_format")]
        id_only: bool,
        /// Fetch missing or week-old Semantic Scholar counts. Otherwise use only the local cache.
        #[arg(long, conflicts_with = "id_only")]
        metrics: bool,
        /// With --json, print paths relative to the collection root.
        #[arg(long, requires = "json")]
        relative: bool,
    },
    /// Compare citation counts from Semantic Scholar.
    ///
    /// Fetch missing or week-old counts by arXiv ID or DOI. Omit terms for
    /// this shelf, or use --in-store to include the entire collection.
    #[command(
        after_long_help = "Examples:\n  pegma metrics grit grass\n  pegma metrics --offline --sort citations\n  pegma metrics --refresh --json"
    )]
    Metrics(crate::metrics::Args),
    /// List papers, filtered by text, methods, relationships, code and documents.
    ///
    /// Combine filters to narrow the results. From a shelf, pass --in-store to search the
    /// whole store. Use --ids for shell pipelines or --json for the complete records.
    #[command(
        after_long_help = "Examples:\n  pegma list transformer --no-code\n  pegma list --method GRIT --related-to grass\n  pegma list --published --preprint-citation --ids"
    )]
    List(list::List),
    /// Search abstracts and saved web pages, with options for TeX sources, HTML, PDFs and code.
    ///
    /// The default search covers abstracts and saved web pages. Select additional sources
    /// explicitly. Quote regular expressions to protect them from shell expansion.
    #[command(
        after_long_help = "Examples:\n  pegma grep 'ZINC.*MAE'\n  pegma grep --tex --code 'rrwp' grit"
    )]
    Grep(search::Grep),
    /// Print a paper's text, from its arXiv HTML, else its TeX, else its PDF.
    #[command(
        after_long_help = "Examples:\n  pegma text platonic --outline\n  pegma text platonic --section 4.1"
    )]
    Text(reading::Text),
    /// Add a paper, book, web page, or GitHub repository to the collection.
    ///
    /// Run inside a shelf to import into the store and include the result on that shelf.
    /// Pass related URLs together for one work. A preview may contact metadata providers.
    #[command(
        after_long_help = "Examples:\n  pegma add https://arxiv.org/abs/2309.00976 --dry-run\n  pegma add https://arxiv.org/abs/2305.17310 --method DotHash\n  pegma add https://github.com/manzilzaheer/DeepSets"
    )]
    Add(Box<add::Add>),
    /// Add a document or repository to an existing paper.
    #[command(
        after_long_help = "Examples:\n  pegma attach grass GRIT --role official\n  pegma attach grit https://proceedings.mlr.press/v202/ma23c.html --version \"ICML 2023\""
    )]
    Attach(attach::Attach),
    /// Print citations as one bibliography, or upgrade arXiv citations to venue records.
    ///
    /// Without IDs, export the current selection. To review published citations before
    /// changing the store, combine --upgrade with --dry-run.
    #[command(
        after_long_help = "Examples:\n  pegma bib grit spse\n  pegma bib --upgrade --dry-run"
    )]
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
        #[arg(long, conflicts_with_all = ["upgrade", "prefer"], add = ArgValueCandidates::new(crate::complete::versions))]
        version: Option<String>,
        /// Prefer an existing citation version, preserving the current cite key (one paper).
        #[arg(long, conflicts_with_all = ["upgrade"], add = ArgValueCandidates::new(crate::complete::versions))]
        prefer: Option<String>,
        /// Citation source URL; --record also accepts versioned arXiv URLs (one paper).
        #[arg(long)]
        from: Option<String>,
        /// Paper IDs; omitted means all papers.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Suggest GitHub repositories mentioned in abstracts and TeX sources, offline.
    #[command(after_long_help = "Examples:\n  pegma find-code ncn grass")]
    FindCode {
        /// Paper IDs; omitted means papers without linked code.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Open a paper's PDF, its code in $VISUAL, or its pages in the browser.
    #[command(
        after_long_help = "Examples:\n  pegma open grit --code\n  pegma open pencil --versions\n  pegma open grit --arxiv 2\n  pegma open pencil --published\n  pegma open grit --google-scholar"
    )]
    Open {
        /// Paper ID, method name, or text naming papers; omitted opens the picker.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        term: Option<String>,
        #[command(flatten)]
        what: locate::What,
    },
    /// Print local paths for a paper and its code.
    ///
    /// By default, print the paper directory followed by its code directories.
    /// Select one target to print only those paths.
    #[command(
        after_long_help = "Examples:\n  pegma paths mplp --pdf\n  pegma paths grit --code --relative"
    )]
    Paths(locate::Paths),
    /// List a paper's web links or print the URLs for one target.
    ///
    /// With no target, print the title and labelled links. Select a target to
    /// print bare URLs, one per line. Looking up links works offline.
    #[command(
        after_long_help = "Examples:\n  pegma links grit\n  pegma links grit --google-scholar\n  pegma links deepsets --code --json"
    )]
    Links(locate::Links),
    /// Summarize pending work, including upstream code, citations and warnings.
    #[command(after_long_help = "Examples:\n  pegma status --offline")]
    Status {
        /// Skip upstream Git checks.
        #[arg(long)]
        offline: bool,
    },
    /// Show citations between collection papers and frequently cited missing papers.
    #[command(after_long_help = "Examples:\n  pegma graph grit gssc --missing 5")]
    Graph(graph::Graph),
    /// Validate the catalogue, then warn about citations and stray files, offline.
    #[command(after_long_help = "Examples:\n  pegma check --strict")]
    Check {
        /// Exit with status 1 when there are warnings.
        #[arg(long)]
        strict: bool,
    },
    /// Find published versions of arXiv papers and record their DOIs.
    #[command(after_long_help = "Examples:\n  pegma venues --dry-run")]
    Venues {
        /// Report findings without changing catalogue.yaml.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs; omitted means papers without a published PDF.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Remove a paper's link to a repository; the repository stays registered.
    #[command(after_long_help = "Examples:\n  pegma detach grass GRIT")]
    Detach {
        /// Paper ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        paper: String,
        /// Repository ID.
        #[arg(add = ArgValueCandidates::new(complete::repositories))]
        repository: String,
        /// Preview the change without saving it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Add papers to a paper's related list.
    #[command(after_long_help = "Examples:\n  pegma relate grass grit gssc --both")]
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
    #[command(after_long_help = "Examples:\n  pegma unrelate grass gssc")]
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
    #[command(after_long_help = "Examples:\n  pegma edit grit")]
    Edit {
        /// Paper ID.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        paper: String,
    },
    /// Recompute a paper's ID from its metadata and update its directory and catalogue paths.
    #[command(after_long_help = "Examples:\n  pegma mv pencil --dry-run")]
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
    #[command(after_long_help = "Examples:\n  pegma name vaswani2017_attention_is_all")]
    Name {
        /// Paper IDs.
        #[arg(required = true, add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Merge a paper catalogued twice into one: files, documents, sources and links.
    ///
    /// The first paper keeps its ID and title. References and shelf selections follow the
    /// merged record. Preview the changes in a clean checkout.
    #[command(after_long_help = "Examples:\n  pegma merge grass greener-grass --dry-run")]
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
    ///
    /// This affects the store and all shelf definitions. To remove a paper from just one
    /// shelf, use pegma exclude.
    #[command(after_long_help = "Examples:\n  pegma rm siggate-gt --code --dry-run")]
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
    /// Update the store's code according to its tracking policy, commit, and refresh the shelf.
    #[command(after_long_help = "Examples:\n  pegma code --dry-run")]
    Code {
        /// Report the updates without making them.
        #[arg(long)]
        dry_run: bool,
        /// Repository IDs; omitted means all repositories.
        #[arg(add = ArgValueCandidates::new(complete::repositories))]
        ids: Vec<String>,
    },
    /// Remove older arXiv PDFs when a newer revision is already local, offline.
    #[command(after_long_help = "Examples:\n  pegma prune-pdfs --dry-run")]
    PrunePdfs {
        /// Preview removals and link updates without writing files.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs; omitted means all papers.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Rename catalogued PDFs and update their catalogue records, offline.
    #[command(after_long_help = "Examples:\n  pegma rename-pdfs --dry-run")]
    RenamePdfs {
        /// Preview all path and metadata changes without writing files.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs; omitted means all papers.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// List cached paper, publication and code notices. Only --refresh contacts providers.
    #[command(
        after_long_help = "Examples:\n  pegma outdated\n  pegma outdated grit --refresh\n  pegma outdated --in-store --json"
    )]
    Outdated(crate::discovery::Outdated),
    /// Update papers and code, refresh metrics and check for publication changes.
    ///
    /// Select one or more categories to restrict the update. Metadata discoveries
    /// are suggestions for review. Only a clean store can install files.
    #[command(
        after_long_help = "Examples:\n  pegma update --dry-run\n  pegma update grit --papers\n  pegma update --code --metrics"
    )]
    Update(crate::discovery::Update),
    /// Check arXiv and OpenReview for missing or newer PDFs.
    ///
    /// With no IDs, check this shelf or the full store when run there. Previews can contact
    /// providers and update the private cache.
    #[command(after_long_help = "Examples:\n  pegma update-papers --dry-run")]
    UpdatePapers {
        /// Check for updates without downloading PDFs or changing the catalogue.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs. Omit to check the current shelf or the whole store.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Download missing TeX sources and arXiv HTML for catalogued arXiv PDFs.
    #[command(after_long_help = "Examples:\n  pegma sources --dry-run")]
    Sources {
        /// Report the missing sources without downloading them.
        #[arg(long)]
        dry_run: bool,
        /// Paper IDs; omitted means all papers.
        #[arg(add = ArgValueCandidates::new(complete::papers))]
        ids: Vec<String>,
    },
    /// Print the shell script that enables completion.
    #[command(after_long_help = "Examples:\n  pegma completion fish")]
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
            "show", "text", "list", "metrics", "open", "paths", "links", "grep", "graph", "bib",
        ],
    ),
    ("Adding", &["add", "attach", "find-code"]),
    (
        "Editing",
        &[
            "edit",
            "method",
            "detach",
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
            "schedule",
            "outdated",
            "update",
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
    fn guide_examples_match_the_cli() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let guides = std::fs::read_dir(root.join("guide")).unwrap();
        for path in guides
            .map(|entry| entry.unwrap().path())
            .chain([root.join("README.md")])
        {
            if path.extension().is_some_and(|ext| ext == "md") {
                let contents = std::fs::read_to_string(&path).unwrap();
                check_examples(&contents.replace("\\\n", " "));
            }
        }
    }

    fn check_examples(examples: &str) {
        for line in examples
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("pegma "))
        {
            let words = shlex::split(line).unwrap_or_else(|| panic!("Unbalanced quotes in {line}"));
            let args = words
                .iter()
                .take_while(|word| !matches!(word.as_str(), "|" | ">"));
            Cli::try_parse_from(args).unwrap_or_else(|error| panic!("{line}\n{error}"));
        }
    }

    #[test]
    fn long_help_examples_match_the_cli() {
        fn visit(cmd: &mut clap::Command) {
            if cmd.get_name() == "help" {
                return;
            }
            if !cmd.has_subcommands() {
                let help = cmd.render_long_help().to_string();
                assert!(
                    help.contains("  pegma "),
                    "Missing example for {}",
                    cmd.get_name()
                );
                check_examples(&help);
                assert!(!cmd.render_help().to_string().contains("Examples:"));
            }
            for sub in cmd.get_subcommands_mut() {
                visit(sub);
            }
        }
        visit(&mut command());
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
