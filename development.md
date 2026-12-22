# Developing Pegma

> **Audience: developers changing Pegma.**
> To use Pegma, read the [user guide](README.md),
> and for the files it reads and writes, see the [catalogue format](catalogue.md).

## Build and test on Linux

Install stable Rust with rustfmt and Clippy, Git 2.31 or newer, and Poppler's `pdfinfo` and `pdftotext`.
On Ubuntu, the system packages are `git`, `git-lfs`, and `poppler-utils`.
Install Git LFS to run the large-file integration test.
The tests run offline once Cargo has downloaded the dependencies.

From the repository root, run the following commands.

```sh
cargo build --locked
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Run `cargo fmt --all` to apply formatting.
The optional [mise](https://mise.jdx.dev) tasks in [mise.toml](mise.toml) expose `format`, `lint`, `test`, `install`, and `upgrade`.
The upgrade task runs `cargo update` within the version requirements in `Cargo.toml`.
Commit `Cargo.lock` whenever dependencies change.

## Contribute

Create a branch for the change and run the formatting, lint, and test checks above before opening a pull request.
Describe the problem, how to reproduce it, and which checks you ran.
For changes to stored data, explain how existing collections are affected and how to migrate them.
CI also runs `cargo package --locked` to verify that the packaged sources build.

## How Pegma is organized

### Concepts

- A **collection** is a Git repository with a root `catalogue.yaml`, `papers/`, and `code/`.
  Every command works on one, and it is one of two kinds (`store::Collection`):
- The **store** holds everything the user has imported.
  Its code repositories are Git submodules, and it alone updates them.
  Any collection without `pegma.yaml` is a store.
- A **shelf** is a local Git repository without a remote.
  Its `pegma.yaml` references a stable shelf ID whose definition is tracked in the store at `shelves/<id>.yaml`.
  `pegma refresh` generates its `catalogue.yaml` and copies its papers and code from the store.
  Definitions own explicit memberships; paper implementation links supply implicit code memberships.
  Local shelf paths remain disposable registry data in the store's Git directory.
  `catalogue::save` refuses to write a shelf's catalogue.

The catalogue is handled as an untyped `serde_yaml::Value`, not Rust structs,
so unknown fields and mapping order survive every rewrite.
`catalogue::validate` checks it after loading and before saving,
and `catalogue::save` writes JSON-quoted flow YAML.

### From command line to command

`main.rs` parses the command line, then:

1. Runs commands that need no catalogue: `store init/path` and `shelf create/build`.
   Without a command, it runs `status --offline` in a store or shelf, and prints the help elsewhere.
   The help lists commands under `GROUPS`, which a test keeps complete.
2. Changes to the `-C` directory, if given, then resolves the `store::Collection` once:
   the nearest `catalogue.yaml` at or above the current directory,
   a shelf if it has `pegma.yaml` and a store otherwise.
   When no collection encloses the invocation directory, `shelf::search` expands the user's ordered `shelf_paths` and finds the first local shelf.
   Commands using this fallback run from that shelf, with the same relative-path semantics as `-C`.
   `store::locate` applies the explicit override, collection, and user configuration in order.
   With `--in-store`, commands run on the selected store.
   `shelves`, `push`, and `pull` can fall back to the configured store without a local shelf.
   Resolve relative `--store` arguments before changing into a discovered shelf.
3. Handles shelf creation, building, renaming and removal, `include`, `exclude`, `refresh`, and `shelves`.
   Membership changes lock the store before the local shelf, update its tracked definition, and commit the store
   before refreshing the shelf.
   Both setup commands prepare and commit a temporary shelf before placing it in the destination.
4. Asks `effect` what the command does.
   It matches every command with no catch-all arm, so a new command does not compile until it picks one:
   - `Read` runs where invoked: a shelf's view, or the store.
   - `Preview` (a store change's `--dry-run`) runs on the store, unlocked.
   - `Change` locks the store (and the shelf), runs on the store, then follows renames (`Follow`),
     includes what `add` reports it added (`add::Added`)
     in the shelf and in those `--shelf` and `--new-shelf` name, which are checked before the command runs,
     commits the store, and syncs the shelf.
     If the store could not be committed, refresh refuses and the command reports that the shelf is not refreshed.
5. `dispatch` runs the command with the root it reads and the store, which holds the code submodules.

`maintenance` coordinates refresh and pull across local shelves.
Batch refreshes deduplicate local shelf paths and check that each still belongs to the selected store.
Only the store has a Git upstream.
Pull fast-forwards the store before rebuilding the selected shelves, and push publishes the store.

### Modules

| Area                  | Modules                                                                                                                                                                                                                                                                                                                                                                                             |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Catalogue and storage | `catalogue` (access, validation, flow YAML), `identity` (the identifiers that make a record one work), `git` (running commands, write lock), `documents` (arXiv identity, PDF names), `net` (curl downloads, PDF checks)                                                                                                                                                                            |
| Papers                | `add`, `arxiv`, `attach` (add a source to a known paper), `openreview` (signed-in submissions and PDFs), `doi` (Crossref and doi.org), `books` (ISBNs, Open Library and Google Books), `web` (web pages: rendering, extraction, Markdown), `merge`, `update` (cached provider checks), `papers`, `source`, `html` (arXiv's HTML: fetching, Markdown), `rename`, `prune`, `bib`, `venues`, `scholar` |
| Code                  | `repository` (GitHub imports as submodules), `submodule` (Git submodule operations), `code` (updates), `findcode` (suggestions)                                                                                                                                                                                                                                                                     |
| Store and shelves     | `store` (location, `store init`, `Collection`), `shelf` (shelf manifests, views, refresh, include/exclude, building, and membership graphs), `shelf::definitions` (tracked selections and validation), `shelf::named` (shelves named with `--shelf` and `--new-shelf`), `shelf::graph` (offline membership projections), `mirror` (shelf code copies), `publish` (`commit` and `push`, checked)     |
| Reading               | `list` (filters), `search` (grep), `term` (terminal width and colour), `show`, `locate` (naming papers by term; `where`; the JSON record), `reading` (`text`, a paper's best text), `tex` (reading TeX sources), `pdftext` (PDF text and its cache), `picker` (skim picker and `open`), `graph`, `status`, `check`, `complete` (shell completion)                                                   |

Every module starts with a `//!` comment saying what it is responsible for.

## Rules every change must keep

1. **Validate, then save last.**
   Build the next catalogue as a copy, validate it, and save it only after all files are in place.
   Before saving, check that `catalogue.yaml` still matches what was loaded ("changed; retry").
   `catalogue::save` also refuses two records holding one identifier (`identity`),
   unless the saved catalogue already had them, so that a clash brought by a Git merge never blocks the `pegma merge`
   that resolves it.
2. **Do not overwrite, and always clean up.**
   Downloads are staged in temporary files and moved into place, existing paths are never replaced,
   and an ordinary failure removes what the command created, or resets to the starting commit when the command commits.
3. **Lock before writing.**
   Mutating commands hold `git::collection_lock`, an OS lock in Git's private directory.
   Commands from a shelf lock the store first, then the shelf.
4. **Commit the store, not the user's work.**
   The store is Pegma's, so `main` commits a mutating command's store changes
   (`git::commit_all`, the command line as the message) when the store was clean before it,
   and otherwise commits nothing and says so.
   Code imports also commit within the command, and need a clean tree
   (`git::clean` ignores untracked files inside submodules).
   Before committing, `git::track_large` puts files of 50 MB or more into Git LFS.
   In a shelf, `shelf::ShelfCommit` commits only the files Pegma writes there, by path (`git::commit_paths`),
   and only those that were clean before the command.
   Pegma pushes only in `pegma push` (`publish`), after checking,
   and `pegma commit` commits the user's own changes after checking them.
   Every commit Pegma makes goes through `git::commit`,
   which marks it with the `Committed-by: pegma` trailer that `push` looks for, and sets `PEGMA` in its environment,
   which its Git hooks (`publish::guard`) let through.
5. **Preview file changes.**
   Commands that download, move, delete, or commit files have `--dry-run`, which prints the plan and changes nothing.
   Catalogue-only edits (`link`, `relate`, `edit`) instead validate before saving.
6. **Network access is explicit.**
   HTTPS goes through `net::curl` with Pegma's user agent, and secrets (such as OpenReview's password and token)
   through `net::curl_secret`, which passes them on curl's stdin, never as arguments.
   Git uses low-speed timeouts.
   `status --offline`, `check`, and the picker never touch the network, and only `pegma push` pushes.
   `update-papers` shares its provider observations, request cooldowns, and advisory lock across
   the store's checkouts through Git's common directory. Preview may record that private state.
   The one other fetch is `web`'s, in which a headless Chromium-family browser renders a web page,
   since pages built by scripts arrive empty through curl.
7. **Shelves are generated.**
   A shelf's `catalogue.yaml`, `papers/`, and `code/` come from the store,
   so changes are made in the store and synced.
   Generated copies never flow back.
   Membership edits change the store-owned definition directly rather than copying a local shelf's selection back.
   Copies are read-only, and a refresh copies only files the store has committed (`shelf::Uncommitted`),
   and refuses uncommitted shelf definitions, so a mistake on either side does not spread.
8. **Rust style.**
   Keep decisions in functions over data and isolate filesystem, network, and command execution where possible.
   Match enum variants explicitly and use `anyhow::Context` to identify the operation that failed.
   Use no `unwrap` outside tests.

## Refresh internals

`Shelf::refresh_with` (in `shelf.rs`) keeps its state in Git's private directory, `pegma/view.json`:
the hash of the generated `catalogue.yaml`, a SHA-256 per paper file,
and per code file the store's blob ID and the copy's size and modification time.
Refresh plans its catalogue and file changes before applying them.
Dry runs use the same plan, and status compares the metadata from the same shelf projection.

**Paper files** follow the store (`shelf::reconcile`).
Each file the store has or the last refresh copied is compared in the store, in the shelf, and as last refreshed:

| Situation                                     | Action                                   |
| --------------------------------------------- | ---------------------------------------- |
| shelf = store                                 | nothing                                  |
| store has it; shelf missing or = last refresh | copy the store's file                    |
| store has it; shelf edited                    | replace the shelf's copy, with a warning |
| store no longer has it                        | delete the shelf's copy                  |

A file only the shelf ever had is left alone.
Pegma reuses a file's recorded hash when its device, inode, size, modification time, and change time match.
An older state file with only hashes populates the metadata on its next refresh.

**The bibliography** is planned from the selected papers' committed citations before any files are copied.
Pegma saves the export only if its contents change.

**Code** is one-way (`mirror.rs`).
The store's `git ls-files` blob IDs show what changed there, and a copy whose size and modification time match
the state is unchanged, so a routine refresh rereads nothing.
Changed or new files are copied, edited copies are replaced with a warning, files gone from the store are removed,
and identical files already in place are adopted.

Before copying anything, refresh asks `git status` about every path it copies from the store,
and refuses if any is uncommitted, untracked files in code checkouts aside.
Copies use `shelf::copy`, which reflinks where the filesystem supports it, removes write permission,
and replaces the target atomically,
and refresh also makes read-only any copy it finds unchanged and still writable.
The store records local shelf paths in `pegma/shelves`, also in its Git directory for batch refreshes and shelf renames.
Membership queries and offline DOT graphs enumerate tracked definitions rather than local shelf paths.
`mv`, `merge`, and `rm` update every definition even when the registry is absent.
`definitions::save` checks the loaded definition before replacing it, and validation rejects unknown fields,
duplicate memberships, missing references, invalid IDs, and symlinked definition paths.
Definitions must reference current store IDs.
Shelf renames change the definition and update the local shelves registered with that store on this machine.

## Tests

`cargo test --locked` runs unit tests (in each module's `tests`) and the integration tests in `tests/`,
which drive the built binary:

| File                    | Covers                                                                                       |
| ----------------------- | -------------------------------------------------------------------------------------------- |
| `workflow.rs`           | importing a paper with its code, attach, citation upgrades, queries                          |
| `import.rs`             | arXiv imports, the picker, bad PDFs, concurrent writers, paper updates, sources              |
| `commands.rs`           | venues, the citation graph, status, open targets, catalogue edits                            |
| `rename.rs`, `prune.rs` | PDF renaming and pruning                                                                     |
| `store.rs`              | the store, overlapping shelves, refresh, citation exports, adding from a shelf, code updates |

The tests run offline and never read the developer's configuration:

- Each test writes its own Git configuration and points `GIT_CONFIG_GLOBAL` at it, with a test identity,
  `protocol.file.allow = always`, and `url.<path>.insteadOf` rules mapping GitHub URLs to local upstream repositories.
- `XDG_CONFIG_HOME` points at a temporary directory, and `PEGMA_STORE` and the OpenReview credentials are removed.
- A fake `curl` script on `PATH` serves fixtures (`tests/fixtures/`, and `support::pdf()` for a valid PDF).
  Every test runs Pegma with `PEGMA_BROWSER=none`, so no real browser reaches the network,
  and the web page test names a fake `chromium` instead.
- Git itself is real, and tests build actual repositories and submodules.
  The tests' own Git commands set `PEGMA=test`, as a deliberate bypass of Pegma's hooks,
  whereas `hooks_send_plain_git_commits_and_pushes_through_pegma` runs Git without it.

Add or change a test with every behaviour change.
Tests of failures should also check that nothing changed: the catalogue, `HEAD`, and the working tree.

## Documentation

- `README.md` is the user guide: every command, with examples.
  Update it with every user-visible change.
- `catalogue.md` is the reference for the files Pegma reads and writes.
- This file is for developers.
  Update it when the architecture, the rules above, or the test setup change.

Commit subjects are short imperative sentences ("Add …", "Make …"),
and the body says why.
