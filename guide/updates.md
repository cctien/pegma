# Keep papers and code current

## Check before reading

```sh
pegma outdated --refresh
pegma outdated
pegma outdated grit --json
```

The first command checks sources that are due. The next two read the results offline.
An empty report means there are no **known** changes. Some sources may never have been checked.
Without IDs the selection is the current shelf or store, including repositories selected separately.
Add `--in-store` for the entire store. With paper IDs only their linked code is included.

When Pegma knows about a change, `list` marks the paper, the PDF picker shows a notice,
and `open` prints notices on stderr before opening the local file. Reading never waits for a provider.
`show` gives the details. The JSON forms of `list` and `show` include an `updates` array.
`outdated --json` groups notices by ID under `papers` and `repositories`.

| Notice | Meaning and next step |
| --- | --- |
| arXiv revision available | The provider reported a higher version. Run `pegma update grit --papers` with your paper ID. |
| OpenReview PDF needs verification | The submission metadata warrants a byte comparison. The PDF may be unchanged. |
| Possible published version | Semantic Scholar associates a venue or DOI with this work. Review it with `pegma venues grit --dry-run`. |
| Publication reported by arXiv | Check the author-supplied DOI or journal reference. |
| Correction, retraction or other publisher notice | Read the linked notice before relying on the local paper. |
| Web article or publisher PDF differs | Compare the source with your copy. A formatting change can also cause a difference. |
| Upstream differs | Compare the pinned commit with the configured branch or tag before moving it. |

A proceedings version, preprint and correction can all be useful. Pegma never substitutes a suggested
publication for your local copy. Use [attach](importing.md#attach-documents-and-code) after review.
Google Scholar stays interactive. Use `pegma open grit --google-scholar` to investigate a title.

## Apply updates

```sh
pegma update --dry-run
pegma update grit --papers
pegma update --code
pegma update --metrics --metadata
pegma update --in-store
```

With no category flags, `update` checks all four categories. Combine flags to restrict it.

- `--papers` installs [arXiv and OpenReview updates](maintenance.md#update-paper-pdfs).
  Add `--available` to restrict the selection to papers with cached revision or verification notices.
- `--code` updates repositories in the selection. The separate `pegma code` command takes repository IDs
  and defaults to all store repositories.
- `--metrics` refreshes missing or week-old [citation counts](citations.md#citation-counts).
- `--metadata` checks publication information, notices for recorded DOIs and opted-in websites.
  Semantic Scholar returns citation counts and publication information in one request.
  This leaves the catalogue and preferred BibTeX entry alone. Use `venues` to record confirmed metadata.

Use a clean store to install changes. Code commits precede PDF updates. Successful changes can be committed
even if another source fails. Inspect stderr and the exit status. From a shelf, Pegma refreshes that shelf
after a change. Run `pegma refresh` on other shelves. No update pushes to a Git remote.

A dry run may update private observations and fetch opted-in website content for comparison.
For a fully offline report omit `--refresh` from `outdated`.

## Configure the checks

These optional settings go in `~/.config/pegma/config.toml` (or under `$XDG_CONFIG_HOME`).
Put top-level preferences before any table headings. Keep your existing store and shelf settings.

```toml
reading_version = "published"

[updates]
keep_revisions = false
recent_days = 1
preprint_days = 14
published_days = 30
archive_days = 90
website_days = 14
per_run = 40
daily_requests = 200
websites = []

[updates.repositories]
GRIT = "tags"
DeepSets = "pinned"
```

The intervals and limits above are the defaults. The two repository entries are examples.

- Set `reading_version = "arxiv"` to prefer the newest local preprint over the last added non-arXiv PDF.
  Set `keep_revisions = true` to retain older arXiv files on update. This does not change your preferred citation.
- Each repository defaults to `"branch"` (upstream default branch). `"tags"` follows the highest stable
  semantic version tag, including annotated tags, with or without a leading `v`.
  A tag may point to an older commit than your current checkout. Preview first.
  `"pinned"` skips upstream checks and updates for that repository ID.
- With `websites = ["publisher.example.org"]`, Pegma checks direct HTTPS PDF sources and saved web articles
  on that exact host. Only opt in for hosts you trust and are allowed to query. Checks use curl, without
  browser rendering or redirects, and send cached validators when available. An unchanged response can
  avoid a download. Otherwise Pegma compares PDF bytes (up to 32 MiB) or extracted article text (up to 4 MiB of HTML).
  This requires curl 7.83 or newer. Signed URLs can expire.

Discovery uses the arXiv submission month when available. It checks recent preprints (under three months)
and unpublished OpenReview submissions daily, then older preprints under a year every three days,
then every two weeks. Published copies are checked monthly, or every 90 days for arXiv records
at least three years old. Repository checks are daily. Explicit `update-papers` uses its own 24-hour
freshness threshold on the same observations.

Crossref checks use the DOI's recorded relationships and publisher notices. If Crossref has no record,
Pegma checks DataCite. Coverage depends on deposited metadata. OpenReview requires
[credentials](importing.md#openreview). A Semantic Scholar key is optional.

Discovery batches identifiers and shares a daily budget across the user's stores (UTC days).
A check that runs out of requests reports incomplete work. Later runs reuse successful observations.
The budget counts provider requests and Git remote checks during discovery, including authentication and fallback APIs.
It also applies to the optional scheduled installation step, with its own per-run allowance.
Explicit imports and ordinary file updates are paced separately. Rate limits can still occur.
Keep the user cache directory writable. These observations and cooldowns stay out of Git.

## Schedule checks on Linux

Scheduling is optional. With a running systemd user manager and a persistent installation of Pegma, run

```sh
pegma schedule enable --dry-run
pegma schedule enable
pegma schedule status
pegma schedule disable
```

The timer checks one whole store every six hours with up to 30 minutes of random delay.
A missed run can catch up when the user manager starts again. The service exits after each run.
See its output with `journalctl --user -u pegma-updates.service`.
The service uses the user manager's environment. Configure credentials there if necessary.
Pegma does not write credentials into the unit files.

Add `--notify` at enable time for a desktop summary when notices change (requires `notify-send`).
Add `--apply` only if you want a successful check to run `update --papers --available` in the store.
This can replace old revisions and commit files. Code and suggested publications always require manual action.
Disable the existing timer before changing options, moving the store or changing the binary path.

For cron, run `pegma --in-store outdated --refresh` with the full executable path and the appropriate
store and environment. Use one scheduler per store.
