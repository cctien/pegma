# Maintain a collection

For unified updates and scheduled checks, see [Keep papers and code current](updates.md).

## Collection status

```sh
pegma status
pegma status --offline
```

`status` lists code whose pin differs from its tracked branch or tag, citations `bib --upgrade` can replace,
arXiv PDFs without TeX source, papers without PDFs or linked code, preprints without a recorded venue,
provisional IDs, `check` warnings, and uncommitted changes.
It compares pinned commits with upstream targets using the shared Git request limit.
`--offline` skips Git remotes. Use `update-papers --dry-run` to check paper providers.
`pegma` with no command, inside a store or shelf, runs `pegma status --offline`.

## Check the collection

```sh
pegma check
pegma check --strict
```

`check` validates the catalogue (paths, relationships, arXiv identities, duplicate documents) and fails on errors.
It then warns, offline, about:

- papers catalogued twice: two holding one identifier (arXiv ID, DOI, OpenReview page, ISBN, or Google Books volume),
  or with the same or similar titles unless their identifiers or editions tell them apart (resolve
  with `pegma merge`);
- citation files that do not parse, hold other than one entry, or whose `eprint` differs from the paper's arXiv ID,
  and cite keys shared by two papers;
- PDFs inside paper directories that no document records (grouped per folder, with `source/` folders
  and TeX source directories skipped);
- folders under `papers/` that no paper uses.

Warnings do not change the exit status unless `--strict` is given.

## Update paper PDFs

```sh
pegma update-papers --dry-run
pegma update-papers dothash
pegma --in-store update-papers
```

With no IDs, the command checks the current shelf or the whole store when run in the store.
It checks recorded arXiv and OpenReview sources in batches. OpenReview uses the existing
[credentials](importing.md#openreview). A preview checks metadata and reports which PDFs need verification.
It downloads no PDFs.

By default Pegma keeps one current revision per source when an update installs a new PDF.
To keep older arXiv versions alongside new ones set `keep_revisions = true` in the `[updates]` section
of `~/.config/pegma/config.toml`. Explicit `prune-pdfs` still removes older revisions.
An arXiv update replaces superseded PDFs and their source bundles and HTML, then installs the new revision's available assets.
An updated OpenReview PDF replaces the copy from the same submission. Pegma compares PDF hashes before replacing it.
A paper can keep its arXiv and OpenReview copies alongside other published editions.

All shelves for a store share a 24-hour check cache in the store's Git directory.
Previews reuse and populate the cache. If a provider rate-limits Pegma, later requests to that provider wait for its retry window.
An incomplete run reports unchecked sources and exits unsuccessfully after committing any updates that finished.
Use `pegma push` to publish installed PDFs and `pegma pull` to retrieve them on another computer without querying publishers.

## Find published versions

```sh
pegma venues --dry-run
pegma venues
pegma venues pencil lrgb-gap
```

`venues` checks papers without a published PDF (or the named papers)
against arXiv's author-supplied DOI and journal reference, and Semantic Scholar's venue, DBLP key, and DOI.
It prints what it finds and records a non-arXiv DOI as `sources.published_version`,
so `pegma bib --upgrade` can use it, and a DBLP-confirmed label such as `ICML 2023` as the paper's `venue`,
which `list`, `show`, and `attach` use.
Existing, different values are kept and reported.
For each paper it suggests an `attach` command:
the recorded proceedings page when there is one, otherwise a `--version` label such as `KDD 2024`.
The year comes from the DBLP key rather than Semantic Scholar, whose year is often the preprint's,
so without DBLP the label reads `ICLR <year>` for you to fill in.
Set `SEMANTIC_SCHOLAR_API_KEY` if the shared rate limit is hit.
Without Semantic Scholar, arXiv metadata is still used.
Papers with an OpenReview page (`sources.openreview`) also get the venue OpenReview states,
such as `ICLR 2023` from "ICLR 2023 notable top 5%", which takes precedence over DBLP.
This needs [OpenReview credentials](importing.md#openreview).
Recording allows uncommitted changes and edits only `catalogue.yaml`.

## Edit the catalogue

```sh
pegma attach grass GRIT --role official
pegma detach grass GRIT
pegma relate grass grit gssc --both
pegma unrelate grass gssc
pegma method add ma2023_graph_inductive_biases GRIT
pegma edit grit
pegma mv pencil --dry-run
pegma name vaswani2017_attention_is_all
pegma merge grass greener-grass --dry-run
pegma rm siggate-gt --code --dry-run
```

`attach` connects an existing repository to a paper or updates its role.
New connections default to `reference`. Omit `--role` to keep an existing role.
`detach` removes the connection and keeps the repository and its files.
`relate` appends related paper IDs (`--both` adds the reverse links),
and `unrelate` removes them in both directions.
These edit only `catalogue.yaml`, allow uncommitted changes, and validate before saving.

`method add <id> <name>…` adds one or more lookup names to an existing paper.
Quote a name that contains spaces.
Pegma ignores surrounding whitespace and case when checking for duplicates and keeps the first spelling.

`edit` opens the paper's record in `$VISUAL`, `$EDITOR`, or `vi` as flow YAML and validates it on exit.
An invalid record can be edited again, and declining leaves the catalogue unchanged.
Use `mv` rather than `edit` to change an ID.

`mv <id>` recomputes the paper's ID from its title, author, and year.
If the new ID is already in use, the rename stops before changing the collection.
A successful rename keeps the paper's catalogue position and updates other papers' `related` lists and shelf selections.
The directory is renamed to match the resulting ID, including when the ID already matches the metadata.
The catalogue paths follow the move.
BibTeX keys and historical `original_path` fields are preserved.
Use `mv --keep-directory` to change the ID while preserving every file path.
`mv` also settles a provisional ID, and `name` keeps provisional IDs as they are, without renaming them.
To review existing IDs against the import naming rules, run `pegma infer-ids`.
It uses the title, the first author in the preferred citation, and the arXiv submission year or the date in the citation.
It reports collisions and insufficient metadata for review.

Use `pegma migrate-paper-ids --dry-run` to preview a migration to the current naming rule.
Run `pegma migrate-paper-ids` to update the IDs, directories, and shelf selections together.
The migration preserves citation keys.

Use `pegma migrate-paper-directories --dry-run` to preview directory moves based on the IDs already in the store.
Run `pegma migrate-paper-directories` to apply the moves together.
Run `pegma refresh --all-shelves` afterwards to update local shelf catalogues.

`rm` removes a paper, its directory, and references to it from `related` lists.
Repositories no other paper links are kept unless `--code` also removes them and their submodules.

`merge <keep> <other>` folds a paper catalogued twice (for example once from arXiv and once, under another title,
from OpenReview) into `keep`, which keeps its ID and title.
The other paper's files move into `keep`'s directory (identical files are dropped,
and different files with the same name stop the merge), and its documents, methods, sources,
code links, and related papers are added, as is its abstract if `keep` has none.
A published citation replaces a preprint citation, under `keep`'s cite key.
Conflicting sources keep `keep`'s value and are reported.
Catalogue references to the other paper now point to `keep`, including shelf selections.

`mv`, `merge`, and `rm` need a clean working tree, preview with `--dry-run`,
and can be undone with `git restore` until committed (in the store, Pegma commits them).

## PDF filenames and migration

PDF names have three parts: the catalogue title, the kind of copy, and which copy it is.
Preprints name the exact arXiv revision, whereas published PDFs name the venue:

```text
Attention Is All You Need - preprint - arXiv 1706.03762v7.pdf
Attention Is All You Need - published - NeurIPS 2017.pdf
```

`add` and `update-papers` name preprints this way, and `attach` names published PDFs.
Sorted by name, a paper's copies group by kind.
The venue is a short label such as `ICML 2023` or `GRaM Workshop at ICML 2024`, recorded as the document's `venue`.
Paper directory IDs stay stable.
Capitalization and Unicode are preserved,
but whitespace is collapsed, control characters are removed, and filesystem-reserved punctuation (`<>:"/\|?*`)
is replaced with spaced hyphens.
Leading/trailing spaces, dots, and hyphens are trimmed, and an empty title becomes `Untitled`.
Filenames are limited to 200 UTF-8 bytes by shortening only the title, at a word boundary when possible.
The full arXiv identifier and revision, or the venue, are always retained.
Legacy IDs use a hyphen in place of their slash, e.g. `arXiv hep-th-9901001v12.pdf`.

Existing paths remain valid.
Changing a catalogue title affects future downloads,
but existing PDFs move only when explicitly migrated:

```sh
pegma rename-pdfs --dry-run
pegma rename-pdfs dothash pencil
pegma rename-pdfs
```

The command works offline, selecting paper IDs or all papers by default.
It renames catalogued arXiv PDFs with identifiable revisions and published PDFs with a venue,
preserves their current parent directories, and records the identity it named them by:
`arxiv: {id, version}` or `venue`.
A published PDF uses its document's `venue`, or the paper's `venue` when it is the paper's only published PDF.
One with neither is reported and left alone, so record a venue (`pegma venues` or `pegma edit`) and rerun.
It preserves PDF bytes, version descriptions, and `original_path`.
Source assets are unchanged.

`--dry-run` previews every rename without changing files or using the network.
Applying changes requires a clean Git working tree and uses the collection write lock.
All destinations and metadata are checked before writing.
Existing files and case-insensitive naming conflicts are rejected.
Ordinary I/O failures roll back completed changes.
Migration uses hard links in the paper's existing directory, so the filesystem must support them.
If a process or power failure interrupts a migration, use the clean Git baseline to inspect and recover it.
Review and commit the resulting files yourself.
Repeating the command after a successful migration makes no changes.

## Remove older local arXiv revisions

```sh
pegma prune-pdfs --dry-run
pegma prune-pdfs floydnet gssc
pegma prune-pdfs
```

`prune-pdfs` works offline.
For each selected paper (or all papers when IDs are omitted),
it keeps the highest arXiv revision already catalogued locally and removes strictly older arXiv PDFs
and their document records.
For example, local v1, v3, and v7 become just v7, and no newer revision is downloaded.
Copies of the same highest revision are retained.
Each removed revision's source bundle and archived HTML are removed along with its PDF.
Published and uncatalogued PDFs are preserved.
Revisions come from structured arXiv metadata or the supported legacy catalogue fields, never from filenames.

The command validates the newer local PDF with `pdfinfo` before deleting an older one.
Missing, corrupt, or symlinked PDFs and conflicting metadata stop the cleanup.
`--dry-run` previews removals without changing files.
Applying removals requires a clean working tree and holds the collection lock,
and completed changes roll back on ordinary I/O errors.
Temporary recovery hard links are kept beside the original PDFs until cleanup completes.
An interruption may leave `.pegma-prune-*` recovery directories,
so inspect those and Git before retrying.

Retained files and document metadata are unchanged.
Review and commit the cleanup yourself.
Repeating it does nothing.

Use `update-papers` to download a new revision and replace older ones,
or `prune-pdfs` to clean up older copies when the newer revision is already local.
