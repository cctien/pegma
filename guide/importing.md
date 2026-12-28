# Import papers, books and code

## Import from arXiv

```sh
pegma add https://arxiv.org/abs/2309.00976                                # ID dong2023_pure_message_passing
pegma add https://arxiv.org/abs/2305.17310 --method DotHash
pegma add https://arxiv.org/abs/2309.00976 --method MPLP --method MPLP+
pegma add https://arxiv.org/abs/2309.00367 --related graphgps --dry-run
```

Run these inside the store or a shelf, or pass `-C`.
`add` accepts arXiv abstract, PDF, and HTML URLs, including legacy identifiers.
Unversioned URLs resolve to the latest revision, whereas explicit `vN` URLs import that revision.
`--dry-run` fetches metadata and previews the destination without downloading a PDF or changing files.

At import, the catalogue ID supplies the default directory name and cite key.
Pegma infers the ID as `{family}{year}_{slug}` from
the first author's family name, the year the work first appeared (an arXiv preprint's first revision),
and the paper's name, as in `yang2023_leandojo`.
Attaching a published version leaves the ID unchanged.
The slug comes from the title's short name before a colon when present, or its first three words.
Methods are independent lookup names.
A title gives a name when the text before its colon is one to three words, each starting with a capital or a digit,
such as `LeanDojo:` or `Labeling Trick:`, but not a word that titles a kind of paper, such as `Position:` or `Survey:`.
Pegma lowercases the name, folds accents, and replaces whitespace with underscores.
It keeps ASCII letters, digits, underscores, hyphens, plus signs, and periods.
For example, a title beginning with `SUREL+:` gives `…_surel+`.
If the first author has no usable family name, the slug alone becomes the ID.

An ID inferred with no usable first author or year is **provisional** (`provisional: true`).
If the inferred ID belongs to another work, Pegma stops and identifies the conflicting entry.
`pegma list --provisional` lists provisional IDs, and `pegma status` counts them.
Settle an ID before linking to its directory, which can move when the ID changes.
`pegma name <id>` accepts the current ID, and `pegma mv <id>` recomputes it after you correct the metadata.
`bib` warns about provisional IDs on stderr.
Papers already in the collection need no ID.
Repeat `--method` and `--related` as needed.
Methods and code repositories are not guessed from the paper text.

An import creates `papers/<id>/<title> - preprint - arXiv <id>vN.pdf` and `citation.bib`,
then updates `catalogue.yaml` using flow collections.
When arXiv provides it, Pegma also extracts the matching TeX source under `papers/<id>/source/arxiv-<arxiv-id>vN/`,
preserving the bundle's original paths, and, when arXiv renders the revision as HTML,
records the page and keeps it as Markdown under `papers/<id>/html/` for reading and searching
(see [the catalogue format](../catalogue.md)).
PDF-only submissions are imported without either, since arXiv makes its HTML from the TeX.
BibTeX includes authors, title, dates, categories, DOI, and journal reference when supplied by arXiv.
The abstract goes in the catalogue record.
Sources use the unversioned arXiv URL so `pegma update-papers` can check for later revisions.

Duplicates are identified by arXiv ID across URLs and revisions, even under a different catalogue key,
by the published DOI arXiv reports, and by title, so a paper first added from OpenReview is not added again.
A new paper whose title shares most words with another's gets a warning that suggests `pegma merge`,
since versions of a paper are often retitled.
Re-adding one reports its existing key without downloading or changing it,
so use `pegma update-papers <id>` for missing or newer PDFs.
Use `pegma sources [paper-id ...]` to backfill source and arXiv HTML for already catalogued arXiv PDFs,
or `pegma sources --dry-run` to preview the work.
arXiv converts more papers over time, so a revision it has no HTML for yet is asked again by the next `sources`.
Extracted files are left for you to review and track with Git alongside the PDFs.
Backfilling allows uncommitted edits and refuses to overwrite an existing source directory.

Imports allow uncommitted changes.
Existing paths are never overwritten.
Downloads are staged and checked with `pdfinfo`,
and the catalogue is saved atomically only after all paper files are ready.
Ordinary failures roll back the new paper directory.
Pegma serializes mutations with an OS lock in Git's private directory
and rejects catalogue edits detected during import.
A process or power failure during publication may leave an uncatalogued directory,
so inspect it before retrying.
It will not be overwritten.
As with other catalogue writes, YAML fields are preserved but formatting is normalized and comments are not retained.
Imports do not commit or stage files.

The workflow takes inspiration from [Papis add](https://papis.readthedocs.io/en/latest/commands/add.html)
and uses the [arXiv Atom API](https://info.arxiv.org/help/api/user-manual.html)
for metadata rather than scraping article pages.
When the API fails (it answers 429 when overloaded),
Pegma reads the same metadata from arXiv's [OAI-PMH](https://info.arxiv.org/help/oa/index.html) records instead,
one request per paper, with TeX accents in names and titles decoded as Unicode.
Every request to arXiv waits three seconds after the previous one,
as its [terms of use](https://info.arxiv.org/help/api/tou.html) ask.

## Import from OpenReview

```sh
pegma add 'https://openreview.net/forum?id=m1oqEOAozQU' --method BUDDY --method ELPH
pegma add 'https://openreview.net/pdf?id=sNFLN3itAd' --method NCN --dry-run
```

`add` also takes OpenReview forum or PDF links, for papers that are not on arXiv.
It needs [OpenReview credentials](#openreview) and imports only accepted papers:
the published PDF as `<title> - published - <venue>.pdf`,
with the venue from OpenReview (`ICLR 2023` from "ICLR 2023 notable top 5%")
recorded on the document and as the paper's `venue`;
OpenReview's citation, keyed by the catalogue ID;
the abstract in the catalogue record;
and the page as `sources.openreview`.
`--method` and `--related` work as for arXiv.
Use `pegma update-papers` to check for revised OpenReview PDFs.
Only papers with an arXiv PDF can get TeX sources or arXiv HTML through `pegma sources`.

A paper already in the collection, by its OpenReview page or by title, is not added again,
and for a paper added from arXiv, `add` suggests `pegma attach <id> <openreview-url>` for its published PDF instead.
In the other direction, adding the arXiv version of a paper added from OpenReview stops with a hint:
record the arXiv page in its `sources` (`pegma edit <id>`), then `pegma update-papers <id>` downloads the preprint.

## Import by DOI

```sh
pegma add https://doi.org/10.1038/s41467-025-60252-z --method ESA
pegma add doi:10.1145/3580305.3599314 --dry-run
```

`add` takes a DOI (a doi.org URL, `doi:…`, or a bare `10.…/…`) for published papers,
including journal papers with no preprint.
It reads the title, authors, journal or proceedings, year, and abstract from [Crossref](https://www.crossref.org),
and the publisher's citation from doi.org, keyed by the catalogue ID.
The PDF is downloaded when Crossref lists an openly available one,
named `<title> - published - <journal> <year>.pdf` (for example `Nature Communications 2025`);
otherwise the paper is added without a PDF and `add` suggests `pegma attach`.
The DOI is recorded as `sources.published_version`.
Preprints, datasets, and software DOIs are refused,
but an arXiv DOI (`10.48550/arXiv.…`) is treated as the arXiv paper.

### Dagstuhl Publishing

```sh
pegma add https://drops.dagstuhl.de/entities/document/10.4230/LIPIcs.ITP.2025.12
```

For a [DROPS](https://drops.dagstuhl.de/) proceedings or journal paper, pass its document page or DOI.
Pegma reads the publication metadata and PDF link from DROPS, and gets the citation through doi.org.
A missing or invalid publisher PDF stops the import.
`attach` accepts the same document page and DOI for existing papers.

## Import books

```sh
pegma add isbn:978-0-387-31073-2 ~/Downloads/prml.pdf
pegma add 'https://books.google.com/books?id=omivDQAAQBAJ' https://example.com/dlbook.pdf
pegma add https://doi.org/10.1007/978-3-031-01588-5
pegma add ~/Downloads/mackay.bib ~/Downloads/itila.pdf
pegma add ~/Downloads/notes.pdf --book --title "Lecture Notes on Graphs" \
  --author "Ada Lovelace" --year 2024 --publisher "Self-published" --edition "2nd edition"
```

Books and monographs are catalogue entries with `type: book`.
An ISBN (`isbn:…` or its digits, ISBN-10 or -13) takes the title, authors,
publisher, and year from [Open Library](https://openlibrary.org);
a Google Books URL (`books.google.…/books?id=…`,
`www.google.com/books/edition/…/<id>`, or `play.google.com/store/books/details?id=…`) takes them,
with the ISBN and a numbered edition, from the volume's bibliographic information and is recorded
as the `googlebooks` source;
a DOI whose Crossref record is a book takes them from Crossref, with the publisher's citation;
and a local PDF or PDF URL alone becomes a book with `--book` and its details as flags.
`--title`, `--author` (repeatable), `--year`, `--publisher`, and `--edition` also correct what Open Library
or Google Books says.
A PDF (local or a URL) given with an ISBN, Google Books URL, or DOI becomes the book's PDF,
named `<title> - book - <label>.pdf`, where the label is its edition,
publisher, and year (`Pattern Recognition and Machine Learning - book - Springer 2006.pdf`).
Without one, `add` suggests `pegma attach`.
Books without a DOI get a `@book` citation from their details, with the ISBN.
The ISBN is recorded as `isbn` and finds the book again, in any form, as does its Google Books URL.
A book gets an ID from its title and metadata, such as `bishop2006_pattern_recognition_and`.

A `.bib` or `.bibtex` file holding one entry can stand in for the URLs, with the PDF beside it,
and Pegma preserves its cite key.
Its arXiv ID, DOI, OpenReview `url`, or ISBN is used as if given directly,
so an entry with one of these adds a paper or book as usual.
Without one, the entry type decides:
a `@book` (or `@collection`, `@proceedings`, `@reference`, and their biblatex `@mv…` forms)
is a book with the entry's title, authors (or editors), publisher, year, and edition;
`@article` and `@inproceedings` are refused, since a paper needs an identifier;
chapters (`@inbook`, `@incollection`) are refused, since the catalogue holds whole books;
and other types (`@misc`, `@techreport`, `@phdthesis`, …) become books with `--book`,
taking the publisher from `organization`, `institution`, or `school` when it has none.
A book's entry corrects Open Library's or Google Books' details, flags correct the entry,
and the entry is kept as its citation under the catalogue ID.

## Import web pages

Blog posts, documentation, essays, and other writing that has a URL but no arXiv ID,
DOI, or ISBN are added as web pages.
A URL given alone that names no paper, book, code, PDF, or `.bib` file is one:

```sh
pegma add https://lilianweng.github.io/posts/2023-06-23-agent/
pegma add https://karpathy.github.io/2015/05/21/rnn-effectiveness/ --author "Andrej Karpathy"
pegma add https://example.org/article --no-save              # the record and citation, without the article
```

A URL on a paper site (arXiv, OpenReview, doi.org, proceedings and publisher sites, GitHub)
that names nothing Pegma reads is refused rather than taken for a page, since it is more likely a mistyped paper link.
`--web` adds it as a page instead.

Pegma renders the page with the first of `chromium`, `chromium-browser`, `google-chrome-stable`,
`google-chrome`, and `chrome` it finds, headless and in a throwaway profile, so pages built by scripts arrive whole.
Without one, or with `PEGMA_BROWSER=none`, curl fetches the page as served
(`PEGMA_BROWSER` may also name another browser).
It extracts the article as Firefox's Reader View does, and records:

- the page's title, author, site, and publication date, as the page states them,
  which `--title`, `--author`, and `--date YYYY-MM-DD` correct or supply;
- the date you accessed it, and its URL as `sources.web`, without tracking parameters,
  so adding it again under another form of the URL finds it;
- a biblatex `@online` citation with `url` and `urldate`;
- the article as `papers/<id>/page.md`, saved by default:
  Markdown with the page's headings, lists, code blocks, and absolute links, images linked rather than downloaded.
  `pegma grep` searches it, and shelves copy it like a paper's files.
  It is the page as you accessed it, kept for reading and searching, not as an archive.

The ID follows the rule for papers, from the page's author, published date, and title
(`weng2023_llm_powered_autonomous`).
A page that yields little text is reported,
since it may need a login, which the throwaway profile does not have.
`pegma open <id> --web` opens the page itself.

## Import a BibTeX file

```sh
pegma add --bib ~/Downloads/zotero-export.bib --dry-run
pegma add --bib refs.bib
```

`--bib` imports every entry of a BibTeX file, such as a Zotero or Google Scholar export,
that names an arXiv ID (an `eprint` field, a Google Scholar `journal = {arXiv preprint arXiv:…}`, or an arXiv `url`),
a DOI, an ISBN, or an OpenReview `url`, and every `@book` (or other whole-volume type) as a book from its details,
as a one-entry `.bib` file would be.
Each entry becomes one `add`. Pegma infers its catalogue ID and preserves the supplied cite key for papers and books.
Papers already in the collection are found as usual, so repeating an import adds nothing.
Other entries with no identifier are listed as skipped, failures are reported, and the import continues past both.
Use `pegma method add <id> <name>` to add methods to an existing work.

## Import a paper with its versions and code

```sh
pegma add https://arxiv.org/abs/2302.00890 'https://openreview.net/forum?id=sNFLN3itAd' \
  https://github.com/GraphPKU/NeuralCommonNeighbor --method NCN --role official
pegma add https://github.com/Barcavin/efficient-node-labelling https://arxiv.org/abs/2309.00976 --method MPLP
```

`add` takes all of a paper's URLs at once, in any order:
at most one arXiv URL, one OpenReview URL and one DOI, plus proceedings pages and GitHub repositories.
Pegma combines those URLs in one paper record and infers its ID as usual.

1. The paper comes from arXiv when an arXiv URL is given (preprint, TeX source, and arXiv citation),
   otherwise from OpenReview, otherwise from the DOI.
2. Pegma attaches published copies supplied through OpenReview, a DOI, or proceedings pages.
   Copies from a source already attached are reused.
   When a different source would use an occupied filename, Pegma reports the conflict.
   Attach that copy separately with an explicit `--version`.
   A published citation can become preferred while the preprint citation is retained.
3. Each repository is imported and linked to the paper, as `--role` says (default `reference`).

Code imports create commits, so with repositories the collection must be clean.
Pegma checks this before downloading anything, commits the paper as `Add <id> paper` (or `Update <id> paper`
when it only attached a PDF), then imports each repository as described below.
Parts already present are skipped, so a paper found by its arXiv ID, OpenReview page,
DOI, or ISBN gets only what it lacks (an arXiv URL for it adds the preprint), and repeating a command changes nothing.
Pegma refuses source identifiers that point to different catalogue entries.

### Same title, same work?

Identifiers decide which work a paper is ([catalogue format](../catalogue.md)),
but a matching title alone does not, since editions of a book and unrelated papers can share one.
When a catalogued paper has the new one's title:

- it is another work when an identifier shows it (a different arXiv ID or publisher DOI), when its edition differs,
  or when its first author does;
- it is the same work when the first authors agree or the supplied BibTeX entry matches the saved one;
- otherwise `add` stops and asks:
  `--same-as <paper>` adds the URLs, PDF, and code to that paper, and `--new` adds a separate work.
  `--same-as` is refused when an identifier or edition shows the two differ.

If a distinct work would get the same ID, the import stops and identifies the existing work.

After an import (or in a `--dry-run` preview), Pegma lists GitHub links found in the abstract,
the arXiv comment, and the TeX source, with the command to import each.
They are suggestions only, so nothing is imported, and roles are never guessed.
The ICLR style file's notation link is ignored.
For papers already in the collection, `pegma find-code` scans abstracts and TeX sources offline,
by default for papers without linked code:

```sh
pegma find-code
pegma find-code ncn grass
```

When arXiv supplies a DOI for the published version, `add` records it as `sources.published_version`.

## Import code from GitHub

`add` infers the source type from the URL:

```sh
pegma attach pearl https://github.com/ehejin/Pearl-PE --role official
pegma add https://github.com/owner/repository --dry-run
pegma add git@github.com:owner/repository.git
```

GitHub HTTPS, HTTP (normalized to HTTPS), and SSH clone URLs are supported.
Supply the repository root URL, not a branch, file, pull request, or issue URL.
Other Git hosting services are not supported by `add`.

Pegma infers the code ID from the lowercased GitHub owner and repository name, so `ehejin/Pearl-PE` becomes `ehejin_pearl-pe`.
New imports clone the repository as a Git submodule at `code/<id>`, check out its upstream default branch, and register its URL in `catalogue.yaml`.
Re-importing the same GitHub repository reuses its registered ID and path.

In an existing store, preview the migration with `pegma migrate-code-ids --dry-run`, then apply it with `pegma migrate-code-ids`.
The migration updates paper links and saved shelf memberships, and keeps the original submodule paths and pinned commits.
Run `pegma refresh --all-shelves` to regenerate local shelf catalogues.
The default branch is inferred, not stored.
SSH URLs retain SSH transport for private repositories.

Use `attach <paper-id> <github-url>` to link code to an existing catalogue paper.
Use `add <github-url>` to collect a repository on its own, or give both the work URL and the repository URL to `add`.
New links default to `reference`.
`--role official` marks the official implementation.
Attaching an already registered repository uses its existing checkout, regardless of URL form or casing.
An explicit `--role` can change the role of a previous link.

GitHub imports and attachments that change the store require a clean Git working tree with `catalogue.yaml` at the repository root
and a configured Git author identity.
Pegma adds the submodule and the catalogue entry in one commit,
and if any step fails, it resets the collection to where it started and removes the clone.
Existing directories are never adopted or overwritten.
Code imports create local Git commits but do not push.
`--dry-run` permits a dirty working tree and previews the default branch, path, and relationships.
A no-op re-add also succeeds without requiring a clean working tree.

Keep code current with `pegma code` or `pegma code <id>`.
By default each submodule moves to its upstream default branch. You can also [track stable tags or pin code](updates.md#configure-the-checks). Pegma commits the new pins together.
Run from a shelf, it updates the store and then the shelf's copies.
Other shelves pick the changes up at their next `pegma refresh`.
A cron job or systemd timer running `pegma code --in-store` keeps the store's imported code current.

## Attach documents and code

Use `add` to identify or create the catalogue entry and `attach` when you already know its ID.

```sh
pegma add --method DeepSets https://arxiv.org/abs/1703.06114
pegma attach zaheer2017_deep_sets https://proceedings.neurips.cc/paper_files/paper/2017/hash/f22e4747da1aa27e363d86d40ff442fe-Abstract.html
pegma attach zaheer2017_deep_sets https://github.com/manzilzaheer/DeepSets --role official
```

An arXiv URL adds the preprint and its available source and HTML, using the revision in the URL or the latest when omitted.
Once a preprint is attached, use `update-papers` to retrieve newer revisions.
A GitHub URL links a repository as an implementation. Pegma imports it as a submodule if needed.
For a registered repository, pass its ID to work offline. Use `./` before a local filename that matches a repository ID.

```sh
pegma attach grass GRIT --role official
pegma detach grass GRIT --dry-run
```

Both commands accept `--dry-run`. Detaching keeps the repository available for other papers.

```sh
pegma attach grit https://proceedings.mlr.press/v202/ma23c.html --version "ICML 2023"
pegma attach subgraph-sketching 'https://openreview.net/forum?id=m1oqEOAozQU'
pegma attach pencil ~/Downloads/17249_Plain_Transformers.pdf --version "ICML 2026" --page 'https://openreview.net/forum?id=...'
pegma attach spse https://example.org/paper.pdf --version "ICML 2025" --dry-run
```

A proceedings page, DOI, OpenReview URL, or PDF adds a published copy.
Pegma uses the explicit `--version`, the source's inferred venue, or the paper's recorded venue, in that order.
NeurIPS and ICLR proceedings supply a venue from the URL. PMLR supplies the PDF link from the page.
DOI and Dagstuhl records supply an open PDF when available.
OpenReview uses [credentials](#openreview) and requires a label when the submission has no accepted venue.
For a local PDF, Pegma copies the file. Use `--page` to record its landing page.
The document keeps the landing page when known, and a download records its PDF URL and date.

A repeated source or implementation link is a no-op. An occupied filename requires a distinct `--version` label for a different published copy.
PDF previews can query metadata but download no PDFs. Code previews may query the default branch.
Document attachments allow uncommitted changes. Code attachments require a clean store when creating or changing a link.

### OpenReview

Pegma reads `OPENREVIEW_USERNAME` (the account email) and `OPENREVIEW_PASSWORD` from the environment.
Use a secret manager to supply both variables to the command.
Pegma authenticates separately with the current and legacy APIs as needed.
It passes credentials and session tokens to curl on standard input and keeps the tokens in memory for reuse.
Without credentials, save the PDF from a browser and attach the file with `--page <openreview-url>`.
