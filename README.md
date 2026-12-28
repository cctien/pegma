# Pegma

Pegma is a command-line tool for keeping research papers and their reference code together in Git.
Import a paper once, link it to its implementation, and select it for as many projects as you need.
Each project gets a local directory of papers and code that you can search offline.

[Get started](#start-a-collection) · [Manual](https://cctien.github.io/pegma/) · [User guides](#user-guides) · [Rust library](#rust-library)

## Install

Pegma targets Linux.
Install stable Rust and configure your Git name and email so Pegma can commit changes to your collection.
Pegma uses Git for storage, curl for downloads, and Poppler's `pdfinfo` and `pdftotext` for PDF validation and search.
Git LFS handles files of 50 MiB or more.
Opening papers uses `xdg-open`, and Chromium or Google Chrome can render web pages before import.

Install from crates.io with Cargo.

```sh
cargo install --locked pegma
```

For the released commands, see the [0.2.0 guide](https://github.com/cctien/pegma/tree/v0.2.0#readme).
This README and the online manual follow the development branch and include unreleased features.

### Install the development version

With Git and rustup, install the current `main` branch from source.

```sh
git clone https://github.com/cctien/pegma.git
cd pegma
cargo +stable install --locked --path .
```

To update an existing checkout on `main`, run `git pull --ff-only` and repeat the install command.
With a standalone stable Cargo installation, omit `+stable`.

During 0.x, minor releases may introduce breaking changes to commands and file formats.

## Start a collection

Choose a new directory for your store.
The first command records it as your default store.
The second creates a local shelf called `graph-study` in the current directory.

```sh
pegma store init ~/Documents/bookstore
pegma shelf create graph-study
cd graph-study
pegma add https://arxiv.org/abs/2309.00976
pegma list
pegma status --offline
```

The import downloads the paper into the store and adds it to the shelf.
Run `pegma list --in-store` to see papers from all your projects.

Already have a store on another machine? [Clone it and build a local shelf](guide/sync.md).

## How it works

The **store** is the Git repository that keeps every import and each project's selection.
A **shelf** is a local checkout of one selection. Several shelves can share the same paper and its code.

- Reads such as `pegma list` search the current shelf. Add `--in-store` to search everything.
- Changes made from a shelf go to the store first. Pegma commits its changes when the store is clean, then refreshes the shelf.
- Treat shelf copies as read-only. Refresh can overwrite edits to generated files.
- Use `pegma exclude` to remove a paper from a shelf. `pegma rm` removes it from the store and every shelf.

## Everyday use

### Find and read a paper

Run `pegma show` for **fuzzy search** by title, method, venue or ID.
Once you’ve found a paper, type `pegma open dong` and press **Tab** to complete its ID
with [shell completion](guide/collections.md#shell-completion) enabled.

```sh
pegma list "message passing"
pegma show dong2023_pure_message_passing --full
pegma text dong2023_pure_message_passing --outline
pegma open dong2023_pure_message_passing
```

Use `show --full` for metadata, absolute paths, browser links and the abstract in one offline view.
Run `pegma open` for the same fuzzy search over local PDFs. Add `--versions` to choose among all local copies.
Use `pegma open grit --arxiv 2` for a specific saved revision.

### Check citations

Open Google Scholar in your browser or get a citation count in the terminal.

```sh
pegma open dong2023_pure_message_passing --google-scholar
pegma show dong2023_pure_message_passing --metrics
```

Google Scholar searches for the quoted title. Terminal counts come from Semantic Scholar and can differ.
Plain `pegma show` works offline and includes browser links and the last cached count.
Use [`pegma metrics`](guide/citations.md#citation-counts) to compare papers.

### Link the implementation

Preview the repository import, then attach it to the paper. Code imports require a clean store.

```sh
pegma attach dong2023_pure_message_passing https://github.com/Barcavin/efficient-node-labelling --dry-run
pegma attach dong2023_pure_message_passing https://github.com/Barcavin/efficient-node-labelling
pegma paths dong2023_pure_message_passing --code
pegma links dong2023_pure_message_passing --code
```

### Reuse the paper in a second project

Create a sibling shelf and include the existing record. The linked code follows it.

```sh
cd ..
pegma shelf create link-prediction
cd link-prediction
pegma include dong2023_pure_message_passing
pegma shelves dong2023_pure_message_passing
```

### Cite and update

Each refresh writes the shelf's bibliography to `references.bib`.
To save a separate copy for a manuscript and preview available updates, run

```sh
pegma bib > manuscript.bib
pegma outdated --refresh
pegma update --dry-run
pegma bib --upgrade --dry-run
```

Run `pegma outdated` for cached notices. `show` and `open` warn about known updates offline.
Use `pegma update --papers` to install revisions. [Scheduled checks](guide/updates.md#schedule-checks-on-linux) are optional.

## Moving from 0.1.1

| Pegma 0.1.1 | Pegma 0.2.0 |
| --- | --- |
| `where` with local file options | `paths` with the same options |
| `where --urls` | `links` |
| `where --web` or `where --web --code` | `links --paper` or `links --code` |
| `where --html` | `links --html` |
| `link PAPER REPO` | `attach PAPER REPO` |
| `unlink PAPER REPO` | `detach PAPER REPO` |

## User guides

Run `pegma --help` to browse commands by task.
Use `pegma list -h` for a quick reminder or `pegma list --help` for details and examples.

| Guide | Topics |
| --- | --- |
| [Stores and shelves](guide/collections.md) | Project directories, membership, configuration and shell completion |
| [Find and read papers](guide/reading.md) | Search abstracts, PDFs and code, inspect sections and open files |
| [Import papers, books and code](guide/importing.md) | arXiv, proceedings, DOI, OpenReview, BibTeX, web pages and GitHub |
| [Bibliographies and citation graphs](guide/citations.md) | Export references, choose citation versions and explore related papers |
| [Synchronize machines](guide/sync.md) | Clone the store, build shelves, commit, pull and push |
| [Keep papers and code current](guide/updates.md) | Discover revisions, review publication notices and schedule checks |
| [Maintain a collection](guide/maintenance.md) | Check, update, merge, rename and prune |
| [Catalogue format](catalogue.md) | Files and metadata Pegma reads and writes |

## Rust library

[The Rust API](https://docs.rs/pegma/latest/pegma/) lets programs search catalogue metadata and normalize arXiv and GitHub links offline.
Run `cargo doc --locked --lib --no-deps --open` in a source checkout to browse the API.
See the [developer guide](development.md) for build instructions, tests and architecture.

## Licence

Pegma is available under the [MIT licence](LICENSE).
