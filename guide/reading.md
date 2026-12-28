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
pegma paths mplp                  # its directory, then its code directories
pegma open mplp                   # its PDF
```

These commands name a paper by a term:
an exact ID, else a method name (`MPLP+`, `buddy`), else text found in one paper's ID, title, or methods,
ignoring case.
When several papers match, the paper picker opens at a terminal,
but elsewhere they are listed and the command exits with status 2.
Omit the term in a terminal to open the **fuzzy picker**. Type fragments of the ID, title, method or venue,
such as `grph trns` for “Graph Transformers”. Press Enter to select or Esc to cancel.
If a term has no direct match, interactive commands start the picker with that term already entered.
A fuzzy match always needs confirmation. Noninteractive commands and `show --id` with an explicit term
still fail when there is no direct match.
Use [shell completion](collections.md#shell-completion) when you already know the start of the ID.

Use `paths` for files and directories, `links` for URLs, and `open` to launch an application.
In a shelf, paths point to the shelf's copies. Add `--in-store` to use the originals.

See [cached update notices](updates.md#check-before-reading) for revision warnings in the picker and paper summaries.

### Google Scholar

```sh
pegma open grit --google-scholar
pegma links grit --google-scholar
```

Both commands construct a Google Scholar search for the quoted catalogue title.
A title search can return multiple results, especially when different works share a title.
`links` prints the URL offline. `open` sends it to your browser.
Use `links --paper` to print the paper's preferred page or `open --web` to visit it.

### Show

```sh
pegma show pearl
pegma show pearl --full
pegma show pearl --full --metrics
pegma show --id
pegma show pearl --id
pegma show pearl --json
pegma show pearl --json --relative
```

`show` puts the title and ID on separate lines, then shows authors and year from the preferred BibTeX entry when available,
methods, document versions and formats, and linked code.
The summary abbreviates lists of more than three authors. Use `--full` for every name.
The compact summary ends with the links from `links`.
In recognized terminals, the labels are clickable OSC 8 hyperlinks.
Pipes, files, unrecognized terminals and a nonempty `NO_COLOR` get labelled URLs in plain text.

Cached citation counts appear with the source and retrieval date.
If a paper has an arXiv ID or DOI but no observation yet, the summary suggests `--metrics`.
Use `--metrics` to [look up missing or stale counts](citations.md#citation-counts).

Use `show --full` to see metadata, files and web links together.
It shows absolute paths for the paper directory, citation, documents, TeX sources and code.
On a shelf these point to its copies. Pass `--in-store` to see the originals.
The links appear as visible URLs you can copy. Extra destinations include direct PDF downloads
and arXiv HTML when available. An unverified HTML link points to the latest revision when no HTML URL is recorded.
Other recorded sources, related papers and the abstract follow.
Add `--metrics` to refresh missing or stale counts.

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
The `locations` array matches `paths --json` with the same path options.
The `urls` array matches `links --json`. The `additional_urls` array uses the same `label` and `url` fields for extra destinations.
The `authors` array, `year` and `metrics` are separate from the BibTeX history in `citations`.
Only `--metrics` can contact Semantic Scholar. It never edits the catalogue.

### Paths

```sh
pegma paths mplp                  # paper directory, then code directories
pegma paths BUDDY --code --json   # paper ID and code directories
pegma paths mplp --pdf            # all local PDFs
pegma paths mplp --published      # non-arXiv PDFs
pegma paths mplp --tex            # extracted TeX source directories
pegma paths mplp --null | xargs -0 rg 'common neighbor'
```

Paths are absolute, one per line. Use `--relative` for paths relative to the collection root.
`--null` terminates each path with NUL for scripts. `--json` returns the paper `id` and a `locations` array.

### Links

```sh
pegma links deepsets              # title and labelled links
pegma links deepsets --json
pegma links mplp --paper          # preferred web page
pegma links mplp --code           # linked repositories
pegma links mplp --pdf            # online PDF downloads
pegma links mplp --arxiv          # arXiv abstract
pegma links mplp --doi            # publisher DOI
pegma links mplp --html --section 3.2
```

`links` reads the catalogue offline. It lists distinct web sources, a Google Scholar search and linked repositories.
It prefers a landing page to the corresponding download. Some sites require sign-in.
With `--json`, it returns `id`, `title`, and `urls`, an array of objects with `label` and `url`.
With `--null`, it emits just the URLs, each terminated by NUL.

Select one target to print bare URLs, one per line. The selected form uses the same `--json` and `--null` formats as `paths`.
`--pdf` uses recorded downloads and preserves arXiv revisions. Local-only copies have no download link.
`--section` uses saved HTML to find a section by number or title prefix.
Both `paths` and `links` exit with status 1 if the paper or requested target is missing.

### Open

```sh
pegma open                    # pick a paper
pegma open pencil             # preferred local PDF
pegma open pencil --versions  # choose among all local PDFs
pegma open grit --arxiv       # newest local arXiv PDF
pegma open grit --arxiv 2     # local v2
pegma open grit --openreview  # OpenReview copies
pegma open pencil --published # published PDFs only
pegma open grit --code        # the local code, in $VISUAL or $EDITOR
pegma open grit --tex         # the TeX source's main file, in $VISUAL or $EDITOR
pegma open grit --html        # arXiv's HTML page of the newest revision
pegma open grit --html --section method   # at the section whose title has "method"
pegma open grit --web         # proceedings, DOI, OpenReview or arXiv page
pegma open grit --code --web  # linked repositories on GitHub
```

By default the picker lists one PDF per paper. The last catalogued non-arXiv PDF wins,
falling back to the highest local arXiv revision. The same preference applies to `grep --pdf`
and the PDF fallback for `text`. To reverse the preference set `reading_version = "arxiv"`
at the top level of `~/.config/pegma/config.toml`. This leaves the preferred citation unchanged.
Use `--versions` for all copies or `--published` for non-arXiv copies.
With an explicit term, a single matching PDF opens directly. No version selector downloads a missing file.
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
