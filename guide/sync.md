# Synchronize machines

## Set up another machine

Use the same command on a new machine and for later updates.

```sh
pegma --store ~/Documents/bookstore pull --all-shelves --clone-from git@github.com:owner/bookstore.git
```

Pegma clones the store into a missing or empty destination.
On later runs it fast-forwards the existing store from its configured upstream and refreshes its registered local shelves.
Build each local shelf you want on this machine with `shelf build`.

```sh
pegma --store ~/Documents/bookstore shelf build graph-study
```

Use `pegma --store /path/to/bookstore --in-store shelves` to list the available definitions.
If the store uses Git LFS, install it before cloning so that the PDFs are downloaded.
Use `pegma pull` to get changes published to the store, or `pegma refresh` to rebuild a shelf from the store you already have locally.

## Pull, commit, and push

`pegma pull` fast-forwards the store's Git branch and updates its initialised code to the pinned revisions.
It shows Git's output as it runs and announces each shelf refresh before copying files.
If the store clone contains Git LFS pointers from skipped downloads, pull fetches the corresponding content before refreshing shelves.
Install Git LFS on machines that use an LFS-managed store.
From a shelf, it then refreshes that shelf's files from the updated store.
Pulling shelves initialises any code their selections require.
`pull --in-store` updates only the store and initialises all its pinned code, while `pull --all-shelves` also updates its registered local shelves.
From outside a shelf or store, `shelves`, `push`, and `pull` can use the configured store.
When Pegma finds a shelf from the current directory, plain `pull` refreshes that shelf after updating the store.
With `--all-shelves` and an explicit `--store <path>`, add `--clone-from <url>` to clone the store when the destination is missing or empty.
Add `--dry-run` to list the actions without fetching.
Pull refuses uncommitted changes in the store or a shelf it would refresh, and diverged store history.
In a batch it stops if the store fails, and continues with the other shelves if a shelf fails.

Pegma commits its own changes.
Use `pegma commit` to check and commit your changes in the store or a local shelf.
Use `pegma push` to publish the store from either directory.
That shares shelf definitions, papers, and code references through the store.
Shelf-specific files, such as a README, stay local.

```sh
pegma commit -m "Update the shelf README"
pegma push --dry-run                       # check the store
pegma push                                 # publish the store
```

`commit` lists and commits tracked changes. Use `git add <path>` to include a new file.
Collection checks can refuse a commit for any problem `pegma check --strict` reports, such as a stray PDF.
A shelf also refuses a hand-edited `catalogue.yaml`.
A store also refuses an edited or deleted download or TeX source, or a changed code checkout.
Each refusal says how to undo the change.

The store branch must have an upstream.
`push` checks the store and refuses if it has uncommitted changes or fails `check --strict`.
It pushes the current store branch to its configured upstream branch.
It also refuses commits Pegma did not make, listing them, until you check them and pass `--force`;
and, even then, a store that pins code at a commit no upstream branch of that code contains,
which a clone could not check out.
Pegma marks its commits with a `Committed-by: pegma` trailer.

Pegma installs a `pre-commit` hook in the store and in each shelf.
It refuses a plain `git commit` and points to `pegma commit`.
In the store, Pegma also installs a `pre-push` hook that runs the checks of `pegma push`, then Git LFS's own pre-push hook.
Both can be skipped on purpose with `--no-verify`, for example to conclude a merge.
Pegma never replaces another tool's hook of the same name, and installs none where `core.hooksPath` is set.
