# Find and read papers

## List and search papers

```sh
pegma list
pegma list transformer --no-code
pegma list --method GRIT --related-to grass
pegma list --published --preprint-citation --ids
pegma list --repository GraphGPS --json
pegma grep 'ZINC.*MAE'
pegma grep --tex --code 'rrwp' grit
```

`list` prints each paper's ID, title, methods, venue, PDF count, and whether it has a published PDF and linked code.
The optional query matches IDs, titles, methods, and venues without regard to case.

Combine filters to narrow the results. Use `--ids` to pass the selected papers to another command.

Use `--json` to print the matching records.
To order a filtered list by citation count, run `pegma list transformer --sort citations`.
This uses [cached counts](citations.md#citation-counts) and leaves papers with unknown counts last.

`grep` searches abstracts, printed as `<id>:abstract:<text>`, and saved web pages,
case-insensitively unless `--case-sensitive` is given, printing `<path>:<line>:<text>`.
Add `--tex` for extracted TeX sources, `--html` for saved arXiv HTML,
`--pdf` for the text of each paper's PDF (its published PDF, else its newest arXiv revision),
`--text` for each paper's text as `pegma text` reads it, and `--code` for linked repositories.
Name paper IDs to narrow the search.
The pattern is a regular expression in Rust's syntax, which reads extended regular expressions as Git does,
and code is searched with `git grep -E`, in a store's submodules and among a shelf's copies.
The exit status is 1 when nothing matches.

A PDF match is printed as `<path>:p<page>:<line>:<text>`, its line counted within the page.
Poppler's `pdftotext` extracts the text, which takes about a tenth of a second per PDF, on every core.
The text is cached in the store's Git directory (`.git/pegma/text/`, by the PDF's SHA-256, so every shelf shares it),
and a PDF whose size and modification time are unchanged is not read again.
A scanned PDF without a text layer matches nothing.

In TeX, only what is typeset matches.
Comments, `comment` environments, and `\iffalse` blocks are left out, since they often hold withdrawn text.
Add `--comments` to search them too.
`--context N` prints N lines around each match, as `<path>-<line>-<text>`, with `--` between separate stretches.

```sh
pegma grep --tex --context 2 'constant key' platonic-transformers
pegma grep --tex --json 'constant key' | jq '.[] | {path, line, section}'
```

`--json` prints every match as one JSON array, paths resolved (absolute,
or with `--relative` relative to the collection root):
`papers` (the IDs whose text it is: several for shared code), `kind` (`abstract`, `web`, `tex`, `html`,
`pdf`, or `code`), `path` and `line` (`null` for an abstract), `page` (a PDF's, with `line` counted within it),
`column` (the first match's byte offset in `text`, from 1), `section`, `web`, `text`,
and `before` and `after` (the context lines).
`section` is the heading the line falls under:
in TeX the document's numbered heading, `3.2 Method`,
when the main file includes the file (the heading in the file alone otherwise),
and in Markdown the nearest heading above.
`web` is that section on arXiv's HTML page, for a TeX or HTML match whose revision has one
(`https://arxiv.org/html/<id>vN#S3.SS2`; the page alone when the section is not found there),
so a match opens where the paper renders it.

On a terminal, `list` shortens titles so each paper keeps to one line, and `grep` cuts long lines (an abstract is one)
to the part around the first match, coloured.
Piped or redirected output is printed whole and plain, and `NO_COLOR` turns colours off.

## Show, locate, and open a paper

```sh
pegma show pearl                  # a compact paper summary
pegma text pearl --outline        # its sections, and `--section` one of them
pegma where mplp                  # its directory, then its code directories
pegma open mplp                   # its PDF
```

These commands name a paper by a term:
an exact ID, else a method name (`MPLP+`, `buddy`), else text found in one paper's ID, title, or methods,
ignoring case.
When several papers match, the paper picker opens at a terminal,
but elsewhere they are listed and the command exits with status 2.
Omit the term in a terminal to open the picker.
The output and target flags still apply.

`where` and `open` share flags that choose what:
`--pdf`, `--published` (non-arXiv PDFs only), `--code`, `--tex` (extracted TeX sources),
`--html` (arXiv's HTML page, with `--section` for one section), and `--web` for the paper's page online,
or with `--code` its repositories.
`where` prints, whereas `open` opens.
In a shelf, paths point to the shelf's copies,
whereas with `--in-store` they point to the store.

### Google Scholar

```sh
pegma open grit --google-scholar
pegma where grit --google-scholar
```

Both commands construct a Google Scholar search for the quoted catalogue title.
A title search can return multiple results, especially when different works share a title.
`where` prints the URL offline. `open` sends it to your browser.
Use `--web` for the paper's recorded landing page.

### Show

```sh
pegma show pearl
pegma show pearl --full
pegma show pearl --metrics
pegma show --id
pegma show pearl --id
pegma show pearl --json
pegma show pearl --json --relative
```

`show` puts the title and ID on separate lines, then shows authors and year from the preferred BibTeX entry when available,
methods, document versions and formats, and linked code.
The summary abbreviates lists of more than three authors. Use `--full` for every name.
The compact summary ends with the links from `where --urls`.
In recognized terminals, the labels are clickable OSC 8 hyperlinks.
Pipes, files, unrecognized terminals and a nonempty `NO_COLOR` get labelled URLs in plain text.
Plain `where` still prints only filesystem locations.

Cached citation counts appear with the source and retrieval date.
If a paper has an arXiv ID or DOI but no observation yet, the summary suggests `--metrics`.
Use `--metrics` to [look up missing or stale counts](citations.md#citation-counts).
`--full` adds the shelf or store, paths, source URLs, related papers, and abstract.
In full output the paper's own files are shown relative to its directory, and the rest relative to the shelf or store.
`--id` prints one ID followed by a newline.
Without a term, pick a paper interactively.
With an explicit term, a missing or ambiguous match reports an error on stderr with empty stdout.
`--json` prints a structured record with every path resolved (absolute, or relative with `--relative`):
the directory, citation, the abstract,
each PDF with its arXiv revision or venue, each repository with its role, path, and URL, the web page,
sources and related papers, and the catalogue record itself under `record`.
A PDF with TeX source carries `tex: {directory, main}`:
the extracted directory, and the file that is the paper (the top-level file arXiv's `00README.json` names,
else the top-level `.tex` file that starts a document; `null` when none does).
The `authors` array, `year` and `metrics` are separate from the BibTeX history in `citations`.
Only `--metrics` can contact Semantic Scholar. It never edits the catalogue.

### Where

```sh
pegma where mplp                  # the paper's directory, then its code directories
pegma where BUDDY --code          # code directories only
pegma where BUDDY --code --json   # paper ID and code directories
pegma where mplp --pdf            # its PDFs; use --published for published PDFs only
pegma where mplp --tex            # its extracted TeX source directories
pegma where mplp --html --section 3.2   # its arXiv HTML page, at section 3.2
pegma where mplp --code --web     # its repositories' URLs; --web alone, the paper's page
pegma where deepsets --urls      # title and labelled links
pegma where deepsets --urls --json
rg 'common neighbor' $(pegma where mplp)
```

`where` prints paths or URLs one per line.
Paths are absolute unless you pass `--relative` for paths relative to the collection.
`--null` ends each line with NUL.
`--json` returns the paper `id` and the selected `locations` as an array of strings.
By default it prints the paper's directory, which holds its PDFs, citation, and TeX source,
followed by its linked code directories.
It exits with 1 when nothing matches or the paper has none of what was asked for.

`--urls` prints the work's title, then its recorded web sources, a Google Scholar search and linked repositories with labels.
It uses a landing page when available, with a direct PDF URL as a fallback, and deduplicates equivalent URLs.
It reads the catalogue offline, so a URL can still require signing in.
With `--json`, it returns `id`, `title`, and `urls`, an array of objects with `label` and `url`.
With `--null`, it emits just the URLs, each terminated by NUL.

### Open

```sh
pegma open                    # pick any PDF
pegma open pencil             # that paper's PDF; the picker only if it has several
pegma open pencil --published # published PDFs only
pegma open grit --code        # the local code, in $VISUAL or $EDITOR
pegma open grit --tex         # the TeX source's main file, in $VISUAL or $EDITOR
pegma open grit --html        # arXiv's HTML page of the newest revision
pegma open grit --html --section method   # at the section whose title has "method"
pegma open grit --web         # proceedings, DOI, OpenReview or arXiv page
pegma open grit --code --web  # linked repositories on GitHub
```

A PDF picker opens only when a choice remains, among the PDFs of every paper the term matches.
PDFs whose revision has arXiv HTML are marked `HTML`, and Alt-H opens that page instead of the PDF.
`--html` opens the newest revision's page.
When none is recorded, it opens arXiv's page for the latest revision, which exists only if arXiv has converted it,
and says so.
`--section` takes a section number (`3.2`) or the start of a label, else text in a title,
and finds it in the saved HTML.
To open HTML rather than the PDF by default, where a revision has it, set `open` in `~/.config/pegma/config.toml`:

```toml
open = "html"   # or "pdf", the default
```

`--web` prefers `proceedings`, then `published_version`, `openreview`, `arxiv`, and `paper_record` sources.
PDFs and pages open with `xdg-open`, so in the system's default applications
(`xdg-mime default <app>.desktop application/pdf` sets the PDF viewer).

### Read

```sh
pegma text platonic                    # the paper's text: arXiv HTML, else TeX, else PDF
pegma text platonic --outline          # its headings, numbered as the PDF numbers them
pegma text platonic --section 4.1      # one section, with its subsections
pegma text platonic --tex --section method
pegma text platonic --pdf --page 3-5   # pages of its PDF; --pdf PATH names another PDF
pegma text platonic --section 4.1 --json
```

`text` prints a paper's text from the best source it has:
the Markdown of its newest revision's arXiv HTML,
which keeps the PDF's numbering and resolved references with math as LaTeX;
else its newest TeX source, from the main file with each `\input` spliced in,
a `% <file>:<line>` comment where the file changes, and only what TeX typesets (`--comments` keeps the rest);
else the text of its PDF (its published PDF, else its newest arXiv revision),
with a line `=== page N ===` opening each page.
`--html`, `--tex`, and `--pdf` choose the source.

`--section` prints one section with its subsections, named by its number (`3`, `3.2`, `A`) or the start of its label,
else by text in its title, ignoring case.
`--outline` lists the sections with their anchors on the arXiv page, or their files and lines in the TeX,
or a PDF's pages with each one's first line.
`--page` takes `4`, `3-5`, or `[3, 5]` and reads the PDF.
At a terminal the text goes through `$PAGER` (`less -FRX` if unset).
`--json` prints `{id, kind, path, web, outline, text}`:
the source's kind (`html`, `tex`, or `pdf`), the file read (the Markdown, the main TeX file, or the PDF),
the arXiv page or the section on it, the outline, and the text (`null` with `--outline`).

`grep --text` searches the same text, one source per paper.
