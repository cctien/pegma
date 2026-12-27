# Bibliographies and citation graphs

## Citations

```sh
pegma bib > manuscript.bib
pegma bib grit spse
pegma bib --upgrade --dry-run
pegma bib --upgrade grass spse
pegma bib --upgrade pencil --from https://doi.org/10.xxxx/yyyy
pegma bib --upgrade lrgb-gap --from 'https://openreview.net/forum?id=Nm0WX86sKv'
```

`bib` exports one preferred citation per selected paper (all by default) and fails if two entries share a cite key.
`citation.bib` remains the preferred view, with its existing cite key.
`citation.versions.yaml` beside it retains the original BibTeX, source URLs (including aliases),
and matching PDF source URLs for each citation record.
A URL alone does not identify a new citation.
Instead, equivalent BibTeX is deduplicated, while changed metadata is retained as another snapshot.
Citation version IDs are derived from arXiv revisions, PMLR records, OpenReview IDs, DOIs, or venue metadata.

```sh
pegma bib --record platonic-transformers --from https://arxiv.org/abs/2510.03511v3
pegma bib --list-versions platonic-transformers
pegma bib platonic-transformers --version arxiv-2510.03511v3
pegma bib --prefer pmlr-v306-islam26a platonic-transformers
```

Use the IDs printed by `--list-versions`.
Explicit `--version` exports a suffixed cite key, so different versions can coexist in a bibliography.
`--record --from <url>` fetches a citation without changing the preferred record.
It accepts arXiv (including specific revisions), proceedings, PMLR, OpenReview, and DOI sources,
and supports `--dry-run`.
`--prefer` chooses an existing record offline, preserving the default key,
and supports `--dry-run`.
These commands require one paper ID except `--list-versions` and ordinary export.
`pegma show <id> --json` also includes the citation history.

For a manuscript that needs a fixed bibliography, save the selected entries in a `.bib` file tracked with the manuscript.

A paper without `citation.versions.yaml` starts its history from its current `citation.bib`,
so a citation overwritten there earlier must be recovered from Git or its original source.
New imports retain their initial citation immediately.
`pegma update-papers` records metadata for each downloaded arXiv revision and preserves the preferred citation.

`bib --upgrade` adds and prefers the published citation without deleting the preprint record.
It fetches BibTeX from the paper's venue:
NeurIPS and ICLR proceedings BibTeX, the BibTeX on PMLR pages,
OpenReview's citation for accepted papers (with [credentials](importing.md#openreview), without which papers are skipped),
or DOI content negotiation.
For accepted OpenReview submissions without BibTeX, Pegma retains a minimal reference from the submission's title,
authors, forum URL, and venue, rather than inventing publication fields.
It looks in the paper's recorded sources (proceedings first, then OpenReview, then DOIs,
ignoring `code*` keys and Zenodo, figshare, and arXiv DOIs), then a DOI field in the citation.
DBLP blocks scripted access, so it is not used.
A paper whose record cannot be fetched is reported and skipped.
The existing cite key and any `eprint`, `archivePrefix`, and `primaryClass` fields are kept,
and `abstract` fields are dropped.
A fetched title that differs from the current citation and catalogue title is skipped
unless `--from` names the record explicitly,
and `--from` also overrides the published-citation check.
`--dry-run` prints each new entry without modifying either file.
Upgrades and preference changes need the citation file and existing history committed,
so `git diff` shows exactly what changed.
Repeating an import deduplicates identical records.
Paper merges retain both histories, and directory renames carry history files with them.

## Citation graph

```sh
pegma graph
pegma graph grit gssc --missing 5
pegma graph --relate
pegma graph --dot | dot -Tsvg > citations.svg
```

`graph` reads every paper's reference list from Semantic Scholar and reports, for each selected paper,
which collection papers it cites and is cited by.
References match collection papers by arXiv ID, DOI, Semantic Scholar ID,
or exact title (ignoring case and punctuation),
but Semantic Scholar sometimes splits one work into records without those, so a few links can be missed.
It also lists the uncollected papers most often cited by collection papers (`--missing N`,
default 10; at least two citers) with an `add` command, and citation links not yet in either paper's `related` list.
`--relate` adds each cited paper to the citing paper's `related` list,
and edits only `catalogue.yaml`.
`--dot` prints the links as Graphviz DOT.
Papers need an arXiv ID or recorded DOI to be looked up.
