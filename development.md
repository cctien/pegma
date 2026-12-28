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
Run `scripts/check --force` to check formatting, lint, and run the suite without installing any hook tools.

## Enable local checks with mise and hk

The optional [mise](https://mise.jdx.dev) tasks in [mise.toml](mise.toml) include `format`, `lint`, `test`, `install`, and `upgrade`.
To enable [hk](https://hk.jdx.dev) for this clone, review `mise.toml`, `hk.pkl`, and `scripts/check`, then run the following commands.

```sh
mise trust
mise install
mise run hooks
mise run check
```

- Before a commit, hk temporarily stashes unstaged edits and checks Rust formatting.
  It leaves formatting fixes to you.
- Before a push, Pegma checks formatting, Clippy, and tests for each distinct tree being pushed.
  If the checkout has local edits or the pushed tree differs from the checkout, the checks run on a temporary Git archive of that tree.
  This can run build scripts and tests from another branch.
- On a clean checkout, `mise run check` and the push hook share hk's successful check results.
  The key covers project files, the Git tree, tool versions, user Cargo configuration, and selected build environment variables.
  Dirty checkouts and temporary archives bypass the cache.
  Run `mise run check --force` to bypass it after changing other system inputs.
- CI runs `scripts/check --ci`, which always runs the checks and verifies the Cargo package independently of hk.

Run `mise exec -- scripts/test-hooks` to exercise the hooks and cache in temporary repositories with a stand-in for Cargo.
Use `mise exec -- hk uninstall` to remove the local hooks.

## Maintain Rust and dependencies

- Build and test with the latest stable Rust toolchain, including its rustfmt and Clippy components.
- Keep direct dependencies, including development dependencies, on their latest stable releases.
  Run `cargo update` or `mise run upgrade` for updates within the requirements in `Cargo.toml`.
  Review releases outside those requirements separately, adapt the code for breaking changes, and run the checks above before adopting them.
- Respect the version and feature constraints that upstream crates place on transitive dependencies.
- Commit changes to `Cargo.lock` alongside any manifest or code changes so that `--locked` builds and installations use the tested dependency versions.

## Contribute

Create a branch for the change and run the formatting, lint, and test checks above before opening a pull request.
Describe the problem, how to reproduce it, and which checks you ran.
For changes to stored data, explain how existing collections are affected and how to migrate them.
CI also runs `cargo package --locked` to verify that the packaged sources build.

## How Pegma is organized

### Concepts

- A **collection** is a Git repository with a root `catalogue.yaml`, `papers/`, and `code/`.
  `store::Collection` distinguishes stores from shelves.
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

### Library and binary

`src/lib.rs` exposes read-only catalogue metadata, text queries and offline arXiv and GitHub URL parsing.
`Catalogue` reads only the metadata needed for search. The CLI validates the complete checkout before acting on it.
The binary uses the library's `Query`, `Arxiv` and `GitHub` directly.
Keep argument parsing, interactive prompts, Git operations and writes in the binary.
Public library items require Rustdoc. Run `cargo doc --locked --lib --no-deps --open` to browse the API.
`cargo test --locked` includes documentation examples and the external API tests in `tests/library.rs`.

### From command line to command

`main.rs` parses the command line defined in `cli.rs`, then:

1. Applies `-C` and resolves an explicit `--store` relative to that directory.
   When a command needs a collection and none encloses the invocation directory, `shelf::search` checks the configured `shelf_paths` in order.
   A command using this fallback runs from the selected shelf.
   Without a command, Pegma runs `status --offline` in a collection.
   If no collection or shelf search is configured, it prints help.
   If a configured search fails, it reports the paths it tried.
2. Handles completion, store setup and lookup, and shelf creation and building before dispatching commands on an existing collection.
   Both shelf setup commands prepare and commit a temporary shelf before placing it in the destination.
   `store::locate` considers the explicit override, the collection, and the user configuration in order.
   With `--in-store`, commands run on the selected store.
   `shelves`, `push`, and `pull` can use the configured store without a local shelf.
3. Handles shelf renaming and removal, membership edits, refresh, and synchronization.
   Membership changes lock the store before the local shelf and commit the store before refreshing the shelf.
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

| Area | Modules |
| --- | --- |
| Catalogue and storage | `catalogue`, `identity`, `documents`, `policy`, `git`, `lfs`, `net` |
| Import and metadata | `add`, `attach`, `arxiv`, `openreview`, `doi`, `dagstuhl`, `pmlr`, `books`, `web`, `scholar`, `metrics`, `venues` |
| Paper files and records | `edit`, `infer_ids`, `merge`, `update`, `papers`, `source`, `html`, `rename`, `prune`, `bib`, `citations` |
| Discovery and background checks | `discovery`, `monitor`, `limits`, `schedule` |
| Code | `repository`, `submodule`, `code`, `findcode` |
| Store and shelves | `store`, `shelf`, `shelf::definitions`, `shelf::named`, `shelf::graph`, `shelf::search`, `mirror`, `maintenance`, `publish` |
| Reading and navigation | `list`, `search`, `term`, `show`, `locate`, `urls`, `reading`, `tex`, `pdftext`, `picker`, `graph`, `status`, `check`, `complete` |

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
   Before committing, `git::track_large` puts files of 50 MiB or more into Git LFS.
   In a shelf, `shelf::ShelfCommit` commits only the files Pegma writes there, by path (`git::commit_paths`),
   and only those that were clean before the command.
   Pegma pushes only in `pegma push` (`publish`), after checking,
   and `pegma commit` commits the user's own changes after checking them.
   Every commit Pegma makes goes through `git::commit`,
   which marks it with the `Committed-by: pegma` trailer that `push` looks for, and sets `PEGMA` in its environment,
   which its Git hooks (`publish::guard`) let through.
5. **Preview file changes.**
   Offer `--dry-run` for downloads, moves, deletions, and commits.
   A preview leaves collection files and commits unchanged, though provider checks can update the private cache described below.
   Catalogue-only edits (`relate`, `edit`) validate before saving.
   Attaching a registered repository by ID and detaching it also support offline previews.
6. **Network access is explicit.**
   HTTPS goes through `net::curl` with Pegma's user agent, and secrets (such as OpenReview's password and token)
   through `net::curl_secret`, which passes them on curl's stdin, never as arguments.
   Git uses low-speed timeouts.
   `status --offline`, `check`, and the picker never touch the network, and only `pegma push` pushes.
   `update-papers` shares its provider observations, request cooldowns, and advisory lock across
   the store's checkouts through Git's common directory. Preview may record that private state.
   `metrics` and `show --metrics` request citation counts through `scholar` by arXiv ID or DOI.
   The latest observations live in `pegma/semantic-scholar.json` in the store's common Git directory.
   A separate advisory lock serializes refreshes. Readers see complete batches through atomic file replacement.
   Ordinary `show`, `list --sort citations` and `metrics --offline` never refresh the cache.
   `outdated` derives notices from observations and current documents. Only `--refresh` contacts providers.
   Discovery and scheduled installations charge a shared daily budget in the user cache directory.
   `limits` serializes each provider across processes, persists cooldowns and holds its permit through the response.
   `monitor` checks DOI relations and user-selected HTTPS sources. The store's private `discovery.json` holds
   observations, fingerprints and HTTP validators behind a separate lock. `metrics` caches publication data from
   the same batch as citation counts. Ordinary readers never fetch to populate a notice.
   `update` resolves a shelf's intended selection before dispatching existing code and paper updates.
   `schedule` manages optional systemd user units outside the collection and writes no credentials.
   For web imports, a headless Chromium-family browser can render a web page,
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
| `commands.rs`           | venues, the citation graph, cached counts, status, open targets, catalogue edits                            |
| `rename.rs`, `prune.rs` | PDF renaming and pruning                                                                     |
| `store.rs`              | the store, overlapping shelves, refresh, citation exports, adding from a shelf, code updates |

The unit tests in `src/cli.rs` check that the help groups cover all commands and that Clap accepts the command examples in the README, the guides and every leaf command’s long help.
The examples are parsed without running them.

The integration tests run offline in temporary repositories.

- `tests/support/git.rs` sets a repository-local identity for fixture commits and the commits Pegma makes.
- The store and workflow tests set `GIT_CONFIG_GLOBAL` to a temporary configuration with a test identity and URL rewrites that map GitHub URLs to local upstream repositories.
- A fake `curl` script on `PATH` serves fixtures (`tests/fixtures/`, and `support::pdf()` for a valid PDF).
  Every test runs Pegma with `PEGMA_BROWSER=none`, so no real browser reaches the network,
  and the web page test names a fake `chromium` instead.
- Git itself is real, and tests build actual repositories and submodules.
  The tests' own Git commands set `PEGMA=test`, as a deliberate bypass of Pegma's hooks,
  whereas `hooks_send_plain_git_commits_and_pushes_through_pegma` runs Git without it.

Add or change a test with every behaviour change.
Tests of failures should also check that nothing changed: the catalogue, `HEAD`, and the working tree.

## Documentation

- `README.md` introduces Pegma and walks through a first project. Keep its links to the task guides current.
- Update the affected chapter in `guide/` with every user-visible change. List new chapters in `SUMMARY.md`.
- Keep command summaries short for `-h`. Add details in a separate doc paragraph and give each leaf command
  a runnable example in `after_long_help` for `--help` in `src/cli.rs`.
- `catalogue.md` is the reference for the files Pegma reads and writes.
- This file is for developers.
  Update it when the architecture, the rules above, or the test setup change.

### Build and publish the documentation

Install Python 3 and mdBook 0.5.4, then run `scripts/book` from the checkout.
Open `target/site/index.html` to read the manual or `target/site/api/pegma/index.html` for Rustdoc.
The script builds Pegma, reads grouped help and each command's long help, stages a temporary mdBook,
and checks local links in the generated manual. Keep generated pages out of Git.
When changing the CLI help layout, run this build as well as the command tests.

The documentation workflow checks pull requests and deploys the site from `main`.
Select **GitHub Actions** as the publishing source in the repository's Pages settings before the first deployment.
The manual follows `main`. The versioned public library reference on docs.rs follows crates.io releases.

## Commit messages

Commit subjects are short imperative sentences ("Add …", "Make …"),
and the body says why.
