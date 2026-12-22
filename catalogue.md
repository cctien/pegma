# Catalogue format

> **Reference for users**: the files Pegma reads and writes.
> For commands, see the [user guide](README.md),
> and to change Pegma, see the [developer guide](development.md).

Each collection is a Git repository with a root `catalogue.yaml`.
Paths are relative to that root and must resolve inside it.
Use YAML flow maps and lists.

```yaml
{
  repositories: {
    example: {path: code/example, url: "https://github.com/owner/example.git"},
  },
  papers: {
    example: {
      title: "Example paper",
      methods: [Example],
      directory: papers/example,
      citation: papers/example/citation.bib,
      abstract: "We study an example.",
      sources: {arxiv: "https://arxiv.org/abs/2305.17310"},
      documents: [
        {path: "papers/example/Example paper - preprint - arXiv 2305.17310v1.pdf",
         version: "arXiv v1", arxiv: {id: "2305.17310", version: 1}},
      ],
      implementations: [{repository: example, role: official}],
      related: [],
    },
  },
}
```

In the store, repository entries are Git submodules at `path`.
Default branches are discovered from upstream HEAD, so no branch field is needed.
Multiple papers may reference the same repository.
A paper without verified code uses `implementations: []`.

Documents include local paths and version descriptions, and downloads also record `source` and `downloaded`.
Only documents ending in `.pdf` appear in the picker.
ArXiv PDFs added, updated, or renamed by Pegma carry `arxiv: {id, version}`:
`id` is the unversioned arXiv identifier (including the original slash for legacy IDs),
and `version` is a positive integer.
These fields identify the downloaded artifact independently of its filename and human-readable `version` label.
Document and paper source URLs must agree with that identity.
Older catalogues remain readable, since Pegma can recover identity from a versioned document source URL,
or an `arXiv vN` description together with the paper's arXiv source.
Conflicting or incomplete identity metadata stops a migration instead of guessing.
When TeX source is available, the PDF document also carries `tex_source: {path, url, sha256}`.
The path names its extracted directory under `papers/<paper-id>/source/`,
the URL identifies the exact arXiv revision, and the SHA-256 is for the downloaded source archive.
The extracted files can be tracked in Git with the rest of the collection.
PDF-only submissions omit `tex_source`.
A revision with TeX source that arXiv also renders as HTML carries `html: {url, path}`.
The URL is the revision's page, `https://arxiv.org/html/<arxiv-id>vN`.
The path names the Markdown Pegma made of it, `papers/<paper-id>/html/arxiv-<arxiv-id>vN.md`,
and is absent when the page converted poorly (LaTeXML marked more than ten errors), so only the link is kept.
The Markdown keeps the paper's text with math as LaTeX (`$…$`, `$$…$$`, display equations followed by their numbers),
the PDF's section, theorem, and equation numbers, its tables as rows, and its figures as links to arXiv.
Each section heading ends in its anchor on the page, as `## 3 Method {#S3}`.
A revision without `html` has not been found on arXiv yet.
A PDF's optional `landing_page` records the source page or DOI that supplied it.
Its `source` remains the download URL. Both fields let Pegma recognise a repeated attachment.

When an OpenReview update installs a changed PDF, its document records `openreview.revision` and
`openreview.sha256` for the installed bytes. The record also carries the provider's modification time
when available and the observation time, both of which help guard against replacing a newer copy with an older cached observation.

Published (non-arXiv) PDFs may carry `venue`, a short non-empty label such as `ICML 2023` that names the file.
`pegma attach` and `pegma rename-pdfs` write it.
Only published PDFs may have one.

A book or monograph has `type: book` (papers have no `type`) and usually an `isbn` (ISBN-13 digits).
Its `venue` is its label, such as `2nd edition, Springer 2006`, and its PDFs are named `<title> - book - <label>.pdf`.

A web page has `type: web`, its URL as `sources.web` (normalized: HTTPS, no fragment,
tracking parameters, or trailing slash), `accessed` (YYYY-MM-DD, required) and, as the page gives them,
`site` and `published` (YYYY-MM-DD).
Its saved article is a document, `papers/<id>/page.md`, with `source` and `downloaded`,
and its citation is a biblatex `@online` entry.

An optional paper `venue` string, such as `ICML 2023`, names the published version.
`pegma venues` records DBLP-confirmed labels and `pegma attach` uses it as the default version label.

`provisional: true` marks an ID inferred with no usable first author or year.
It is `true` or absent, and `pegma mv` and `pegma name` remove it
([user guide](README.md#import-from-arxiv)).

A record's identifiers decide which work it is:
the arXiv ID, DOI, OpenReview forum, or Google Books volume its source URLs name (an arXiv DOI, `10.48550/arXiv.<id>`,
is its arXiv ID), and a book's `isbn`.
Sources under keys starting with `code`, such as `code_archive`, name code and are left out.
No two records may hold one identifier, so Pegma refuses to save a catalogue that would,
and `pegma check` reports such a pair, which `pegma merge` makes one.

Paper sources containing an arXiv or OpenReview record enable version checks.
Source keys are free-form, but Pegma writes `arxiv`, `proceedings` (NeurIPS, ICLR, and PMLR pages), `openreview`,
`published_version` (DOIs and other publisher pages), and for books `openlibrary` or `googlebooks`.
`pegma bib --upgrade` reads proceedings pages and DOIs from any key except those starting with `code`,
such as `code_archive`.
Published PDFs added by `pegma attach` are documents without `arxiv` metadata,
and downloads record `source` and `downloaded`.
Citation files hold BibTeX.
The optional `abstract` is the paper's abstract as its source gives it (arXiv, OpenReview, or Crossref).
Related entries reference other paper IDs.
The store holds content, bibliographic metadata, and shelf definitions.

`pegma check` validates paths, implementation references, related IDs, and duplicate document paths,
then warns about duplicate papers, citation problems, and stray files.
Prefer `pegma link`, `relate`, `edit`, `mv`, and `rm` over hand edits,
since they validate before saving and keep IDs, paths, and links consistent.
Code and PDF updates require a clean collection working tree,
whereas `pegma add` allows uncommitted changes and writes only a new paper entry and files, unless it imports code,
which needs a clean tree.
`pegma attach` can add a PDF and its document record with uncommitted changes. GitHub attachments require a clean store when changing the collection.
The store commits each change (see the [user guide](README.md#store-and-shelves)),
unless it had uncommitted changes already.
`pegma sources` also allows uncommitted changes while adding only missing source bundles
to existing arXiv PDF entries.
All mutating commands coordinate through an advisory lock in Git's private directory.

## Code import relationships

`pegma add <github-repository-url>` populates `repositories` and adds a submodule.
`pegma attach <paper-id> <github-repository-url>` registers the repository if needed and links it to the paper.
Link roles are `reference` by default or `official` when explicitly set.
Repository URLs can be HTTPS or GitHub SSH clone URLs.
An existing paper can link to several repositories, and one repository can be linked to several papers.
Repository imports create Git commits and require a clean collection,
whereas paper imports allow uncommitted changes.

## Shelves

A shelf's `catalogue.yaml` has the same format and is generated from the store by `pegma refresh`,
and its first line says so.
The store owns a definition for each shelf at `shelves/<shelf-id>.yaml`:

```yaml
{
  "title": "Graph study",
  "papers": ["grit", "grass"],
  "repositories": ["GraphGPS"]
}
```

The filename supplies the stable shelf ID, independent of any local shelf path.
IDs start with an ASCII letter or digit and contain only ASCII letters, digits, hyphens, and underscores.
`title`, `papers`, and `repositories` are required, unknown fields are rejected, and membership lists contain unique store IDs.
An empty shelf has empty lists.
Repositories linked by included papers are inferred and need not be listed.
A listed repository is explicitly selected and stays included independently of those links.
No reverse membership lists are stored on papers or repositories.
`pegma check` validates definitions, including their references.

A local shelf's `pegma.yaml` references the definition:

```yaml
{
  "store": "../../bookstore",
  "shelf": "graph-study"
}
```

`store` is optional and relative to the local shelf.
The `shelf` field is required, and the manifest accepts only `store` and `shelf`.
See [Store and shelves](README.md#store-and-shelves) for building a local shelf.

The shelf's `references.bib` is a Git-ignored export of the selected papers' preferred citations.
Pegma identifies its own export by the first-line comment and writes updates atomically.
A shelf's `path`s hold copies.
For example, `code/<id>` is a copy of the store's submodule checkout, not a submodule.
Pegma keeps the state of the last refresh in Git's private directory (`pegma/view.json`):
paper file hashes, and each code file's store blob, size, and modification time.
The store records local shelf paths in `pegma/shelves` there, independently of tracked shelf definitions.
The registry is disposable and is not the source of membership queries or graphs.

Store mutations update saved shelf selections when a paper or repository ID changes.
Each shelf manifest names its definition by the exact current shelf ID.

## Filename stability

`documents[].path` is the authoritative local path.
It need not follow Pegma's current naming convention.
New downloads use `<title> - preprint - arXiv <id>vN.pdf`, and attached copies `<title> - published - <venue>.pdf`,
inside `directory`,
but title edits never rename existing files automatically.
`pegma rename-pdfs --dry-run` previews an explicit migration, including catalogue metadata updates.
Migration preserves existing PDF parent directories and historical `original_path` fields.
See the [migration workflow](README.md#pdf-filenames-and-migration).

## Removing superseded revisions

`pegma prune-pdfs [paper-id ...] --dry-run` previews an offline cleanup.
It compares numeric revisions within each arXiv identity, validates the highest local PDF,
and removes only strictly older catalogued PDFs.
Applying it also removes their `documents` entries and associated arXiv source bundles and HTML.
Retained records, publication copies, and uncatalogued files are preserved.
Apply without `--dry-run` from a clean working tree.
