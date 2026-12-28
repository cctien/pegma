# Stores and shelves

## Concepts

The store is the Git repository that holds the collection and its shelf definitions.
Each shelf is a separate local repository without a remote. Its `pegma.yaml` selects a definition
from the store. You can rebuild a shelf on another machine from that same definition.

| Data | Where it lives | How to change it |
| --- | --- | --- |
| Paper metadata, documents and citations | Store | Import or edit with Pegma |
| Code | Git submodules in the store | Run `pegma code` to update the pinned revisions |
| Membership | `shelves/<id>.yaml` in the store | Run `pegma include` or `pegma exclude` |
| Local catalogue, papers and code | Shelf | Run `pegma refresh` to rebuild from the store |

A read searches the current shelf unless you pass `--in-store`.
A command that changes a record acts on the store, even when you run it from a shelf.
Pegma commits the change in a clean store and refreshes the current shelf.
Use `--dry-run` where available to preview changes. Previews can contact providers.

## Select papers and code

A paper imported for one shelf is added to another without downloading it or writing its metadata again.

```sh
pegma store init ~/Documents/bookstore  # once; recorded as the default
pegma shelf create graph-study
cd graph-study
pegma include grit grass          # papers, with their linked code
pegma include --related grit      # also the papers related to grit
pegma include                     # pick from the store's papers
pegma include --code GraphGPS     # code not linked to an included paper
pegma exclude grass               # the store keeps it
pegma add https://arxiv.org/abs/2309.00976   # into the store, and into this shelf
pegma shelves                     # every shelf; * marks this one
pegma shelves grit                # shelves that include grit, even without local shelves
pegma shelves --graph memberships # offline DOT graph of shelves and works
pegma shelves --graph shelves     # shared works and Jaccard similarity
pegma shelves --graph works       # works connected by shared shelves
pegma list --in-store             # the whole store, from inside a shelf
```

A shelf ID identifies a selection independently of the local directory.
`shelf create <id> [directory]` creates a new definition and builds its first local shelf.
Creating a new definition requires a clean store.
IDs start with a letter or digit and contain only letters, digits, hyphens, and underscores.
`include` and `exclude` change the store's definition and commit it when the store was clean.
Both accept `--dry-run` to preview membership edits without writing files or commits.
All local copies of that shelf follow the same selection at their next refresh.
`shelf create <id> --from <local-shelf>` creates a separate definition with the same explicit selection.

A definition can exist without a local shelf, so a paper can be filed under shelves from anywhere, including the store:

```sh
pegma add https://arxiv.org/abs/2309.00976 --shelf graph-study --new-shelf link-prediction
pegma include grit grass --shelf graph-study --shelf sparsity
pegma include --new-shelf diffusion-graphs grit   # a new definition
```

`--shelf` names an existing shelf and `--new-shelf` creates one, titled by its ID, and both repeat.
Each `--shelf` must exist and each `--new-shelf` must not,
so a mistyped name is refused, with the closest existing names, before anything is downloaded.
`add` includes what it adds in those shelves as well as in the shelf it runs in,
whereas `include` with either option changes the named shelves instead of the one it runs in.
Both commit every membership change and new shelf with the store's commit.

Use `shelf build` to build a local copy of an existing shelf:

```sh
pegma shelf build graph-study
pegma shelf build graph-study ./bibliotheque --dry-run
pegma shelf build graph-study ./bibliotheque
```

Both `shelf create` and `shelf build` default to a new subdirectory named after the shelf ID.
You can give either command a new or empty directory outside the store, including `.` when the current directory is empty.
Pegma builds and commits the local shelf in a temporary directory before placing it at the chosen path.
Definitions remain available after a local shelf is deleted or the store is cloned to another machine.

## Rename or remove a shelf

Rename or remove a shelf from the store or any local shelf:

```sh
pegma shelf mv graph-study graph-transformers --dry-run
pegma shelf mv graph-study graph-transformers
pegma shelf rm scratch
```

`shelf mv` renames the definition, and a title that was the old ID becomes the new one.
It updates registered local shelves on this machine, including the one from which you run the command.
For a local shelf on another machine, update the `shelf` field in `pegma.yaml` after pulling the store, then run `pegma refresh`.
`shelf rm` removes the definition, and the store keeps the shelf's papers and code.
Remove any local shelf that uses the definition before removing the definition on this machine.
A local shelf on another machine then reports that its definition is missing.
Both accept `--dry-run`.

## Explore shelf relationships

`shelves --graph memberships` exports a DOT graph with solid explicit membership edges and dashed edges for linked code.
`--graph shelves` connects shelves sharing works and labels their edges with the shared works and Jaccard similarity
(the shared count divided by the union count).
`--graph works` connects papers and repositories that occur together and names their shared shelves.
These graphs include implicit code memberships and distinguish paper IDs from repository IDs.
An optional work ID restricts each graph to shelves containing that work.
All three exports work offline and can be rendered with Graphviz, for example:

```sh
pegma shelves --graph shelves > shelves.dot
dot -Tsvg shelves.dot -o shelves.svg
```

## Files and commits

A shelf holds the following files.

- `pegma.yaml`: the stable shelf ID and the store's path.
  Its selection lives in the store's `shelves/<id>.yaml`.
  Linked repositories of included papers are included implicitly.
  An explicit `include --code` keeps a repository selected even if its linked papers leave the shelf.
- `catalogue.yaml`: the store's records for those papers and repositories, written by `pegma refresh`.
  Related papers outside the shelf are omitted.
  Commit it, but do not edit it, and change the store with Pegma commands instead.
- `papers/<id>/`: copies of the store's paper files.
- `code/<id>/`: copies of the store's code checkouts, for reading.
  Code is kept to be read, not run, so the store alone pins and updates it, and shelves follow.

`papers/` and `code/` are ignored by Git, and their files are read-only,
so an editor or a tool refuses to change them by mistake.
Directories stay writable, so tools can still write caches beside the code.
Removing a copy with `rm` asks first, and `rm -f` does not.
On filesystems with reflinks (Btrfs, XFS, APFS) the copies share storage with the store,
so a shelf costs almost no space.
A `.ignore` file keeps them visible to ripgrep and tools built on it.

Every read-only command works on the shelf's view.
Commands that change papers or metadata (`add`, `attach`, `update-papers`, `sources`, `venues`, `bib --upgrade`, `detach`,
`relate`, `edit`, `mv`, `rm`, `rename-pdfs`, `prune-pdfs`, `graph --relate`, and `code`) act on the store,
then refresh the shelf.

Pegma commits what it changes in the store, from a shelf or in the store itself,
with the command as the message (`pegma mv b`).
It pushes only when asked, with `pegma push`.
If the store already had other uncommitted changes, Pegma commits nothing and says so,
so your own edits are never swept into its commits.
It commits what it writes in a shelf the same way:
the shelf's `catalogue.yaml`, `pegma.yaml`, `.gitignore`, and `.ignore`, provided those files were clean before the command.
Use `pegma commit` for your own shelf files.
Pegma also commits shelf manifest changes when it renames a registered local shelf.
`status`, `check`, and `refresh` in a shelf report uncommitted store changes.
Pegma uses [Git LFS](https://git-lfs.com) when it commits files of 50 MiB or more, such as scanned books.
Without git-lfs installed, Pegma leaves them uncommitted and prints the commands to finish.
`check` warns about large files outside Git LFS.
A directory with `catalogue.yaml` is a shelf if it also has `pegma.yaml`, and a store otherwise.

## Refresh generated files

`pegma refresh` refreshes a shelf after the store changes elsewhere.
Copies only follow the store, and nothing flows back,
so files the store changed are copied again, and a paper or code copy edited in the shelf anyway is replaced
(and reported).
It uses only a committed shelf definition and copies only what the store has committed.
If the store has uncommitted changes in its shelf definition or a file the shelf copies, such as a PDF edited or deleted there by mistake,
`refresh` lists them and changes nothing, so the mistake does not spread.
Commit them in the store if they are meant, or undo them with `git restore`.
A store change made from the shelf still runs then, and says the shelf is not refreshed yet.
`refresh --dry-run` previews this.
If selected code has yet to be checked out, refresh initialises it at the store's pinned revision.
`status` and `check` say when a shelf's catalogue differs from the store's current selection.
Both pull and refresh copy the shelf's papers and code and generate `references.bib`.
This Git-ignored file holds the same entries as `pegma bib`.
Use `pegma refresh --all-shelves` to refresh the selected store's registered local shelves.
Run it from anywhere with `--store <path>`, or use `--dry-run` to preview the refreshes.
Pegma reports local shelves with uncommitted changes and continues refreshing the others.
Pegma updates the bibliography only when its contents change.
If export fails, for example because two papers share a cite key, Pegma warns and keeps the previous export while refreshing the other shelf files.
If the shelf already has a user-owned `references.bib`, Pegma leaves it in place and reports the conflict.

`mv`, `merge`, and `rm` update every store-owned shelf definition, even when no local shelf is present.
After pulling the store, an existing local shelf refreshes from the updated definition.

## Choose a store

`--store` selects a store explicitly, and `PEGMA_STORE` supplies the same override when the flag is omitted.
Otherwise Pegma uses the enclosing store, or the `store` entry of the enclosing shelf.
When neither supplies a store, Pegma uses `store` in `~/.config/pegma/config.toml`, which `pegma store init` writes:

```toml
store = "~/Documents/bookstore"
```

The `store` path may start with `~/` or be relative to the file that defines it.
`pegma store path` prints the selected store, and `--in-store` runs a command on that entire store.

## Work from a project directory

Run inside the store or a shelf, or pass `-C <directory>` to run as if started there:

```sh
pegma -C ../graph-study status
pegma -C ../graph-study check
pegma -C ../graph-study paths dothash
pegma -C ../graph-study open dothash
pegma -C ../graph-study code --dry-run
pegma -C ../graph-study update-papers --dry-run
```

`paths` prints the directories of a paper and its code, and `open` opens its PDF
(see [Show, locate, and open a paper](reading.md#show-locate-and-open-a-paper)).
Like `git -C`, `-C` sets the starting directory.
A relative `--store` path is resolved from that directory, including when Pegma finds a shelf elsewhere.

To use Pegma directly from a project directory, set an ordered shelf search in your user configuration, `~/.config/pegma/config.toml`:

```toml
shelf_paths = ["./bibliotheque", "../${PWD##*/}-bibliotheque"]
```

If the current directory is outside a shelf or store, Pegma tries those paths in order and uses the first local shelf it finds.
A symbolic link to a shelf works too.
For example, from `~/Documents/research/lemma-next`, Pegma tries `lemma-next/bibliotheque` first and then the sibling `lemma-next-bibliotheque`.
The selected shelf becomes the command's working directory, as with `-C`.
If no shelf matches, commands that need a collection report the paths they tried.
Store-only commands can still use the configured store, and initialisation runs in the requested directory.

The templates support absolute paths, paths relative to the invocation directory, a leading `~/`, `$PWD` or `${PWD}` for the invocation directory, and `${PWD##*/}` for its basename.
Pegma expands these forms directly, without evaluating shell commands or globs.
Set `shelf_paths = []` to disable the search.

## Shell completion

After setup, type `pegma open ` and press **Tab** to browse paper IDs, or type the first few letters to narrow the choices.
Pegma reads the local catalogue on demand, so newly imported papers appear without restarting the shell.
Shells that support descriptions can also show titles and repository URLs.
`pegma completion <shell>` prints the script that enables them for bash, zsh, fish, elvish, or PowerShell.
Run the line for your shell. Regenerate the script if you move the Pegma binary.

```sh
pegma completion fish > ~/.config/fish/completions/pegma.fish
pegma completion bash > ~/.local/share/bash-completion/completions/pegma
pegma completion zsh > ~/.local/share/zsh/completions/pegma.zsh  # source it after compinit
```

For Bash, the example assumes `bash-completion` is installed. The same script works with ble.sh.
Regenerate older Bash scripts to pick up improved quoting on Bash 4.4 and newer.
For example, completing `pegma list --venue IC` can insert `ICML\ 2024` as one argument,
even if the current directory contains a folder named `ICML 2024`.
Completing that folder after `-C` keeps its trailing slash.
To try it for the current Bash session, run `source <(pegma completion bash)`.

Completion looks for a collection in the current directory or its ancestors, then checks the configured `shelf_paths`.
Put `-C`, `--store` and `--in-store` before the value you want to complete.
Commands, options, paper IDs, repository IDs and shelf names all support completion.

- Try `pegma list --method ` or `pegma list --venue ` followed by **Tab** for values from the collection.
- Name one paper first to complete `open --arxiv`, `text --pdf`, or `bib --version` and `--prefer`.
- Complete `--section` from saved arXiv HTML with `text`, `open --html` or `links --html`.
  For example, type `pegma text grit --section ` and press **Tab**. Quote a heading that contains spaces.
