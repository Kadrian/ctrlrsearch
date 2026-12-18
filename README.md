# ctrlrsearch

Shell history for zsh, for two keys: Ctrl-R and arrow-up. Every command goes into one local SQLite file, and a picker below the prompt searches it. No sync, no account, no daemon, no config file, and no networking code. Rust + ratatui.

![ctrlrsearch in a terminal: searching the history with Ctrl-R, editing and running a command from it, walking back with arrow-up](demo/demo.gif)

## Install

With Homebrew, on an Apple Silicon Mac:

```sh
brew install kadrian/tap/ctrlrsearch
```

If Homebrew refuses to load a formula from an untrusted tap, run `brew trust --formula kadrian/tap/ctrlrsearch` first.

Anywhere else, with Cargo (needs Rust 1.89+):

```sh
cargo install --locked --git https://github.com/Kadrian/ctrlrsearch
```

Then add this to `~/.zshrc` and open a new terminal:

```sh
eval "$(ctrlrsearch init zsh)"
```

Put the line after anything else that binds arrow-up or Ctrl-R (oh-my-zsh, fzf's key bindings, a vi-mode plugin): the last one to bind a key gets it. To leave one of the two keys alone, pass `--no-up` or `--no-ctrl-r`.

zsh's own history file is not touched and keeps being written. If ctrlrsearch cannot open its history, both keys fall back to what they do in plain zsh, with the reason shown below the prompt.

### An existing history

ctrlrsearch starts empty: it records from the moment it is loaded, and reads neither `~/.zsh_history` nor the history of any other tool. To bring an old history over, its entries go into the table described under [Storage](#storage). A coding agent can do that for you. Once ctrlrsearch has recorded a command, so that its file exists, ask it something like this, with the path of your old history in place of `~/.zsh_history`:

> Copy my shell history from ~/.zsh_history into ctrlrsearch's history, the SQLite file ~/.local/share/ctrlrsearch/history.db. Its table is described under "Storage" in https://github.com/Kadrian/ctrlrsearch. Make a backup of the file first, and don't create it anew or change its table. Don't print or quote any of the commands: a shell history holds secrets.

## The picker

Ctrl-R and arrow-up open it in the 20 lines below the prompt. The most recent command sits at the bottom, right above what you type, so arrow-up keeps walking back in time.

| Key | Action |
|---|---|
| `Enter` | run the selected command |
| `Tab` | put it on the prompt, to edit it first |
| `Esc` `Ctrl-C` `Ctrl-G` | leave; the prompt stays as it was |
| `↑` `Ctrl-P` / `↓` `Ctrl-N` | older / newer |
| `PgUp` / `PgDn` | a page older / newer |
| `Ctrl-R` | switch between all history, this directory, this session |
| `Ctrl-X` `Ctrl-X` | delete the selected command from the history, every run of it; no undo |
| `Ctrl-U` `Ctrl-W` `←` `→` `Home` `End` | edit the query: delete back to its start, delete a word, move |

What is on the prompt when the picker opens becomes the query. Resizing the window closes the picker.

**Searching.** A query is words separated by spaces, and every word has to match. Commands that contain the words as written come first, the most recent at the bottom. After them come the fuzzy matches, where the letters of a word appear in order but with gaps (`dkr up` finds `docker compose up -d`), best match first. A word in lower case matches either case; a word with an upper-case letter in it matches only in the case it was typed in (`Make` finds `Makefile`, not `make test`). The same goes for accents: `uber` also finds `über`, `über` only itself.

**Arrow-up** differs from Ctrl-R in two ways. It lists what ran in this terminal before everything else, so arrow-up, Enter repeats the last command of this shell, not of another window. And arrow-down from the newest entry closes the picker again. Inside a command of several lines, arrow-up moves the cursor up a line, as it always did.

## What is recorded

For every command: the command line, when it started, how long it ran, its exit status, the directory, an id of the shell session, and `host:user`. Never its output.

A command that starts with a space is not recorded, and neither is one that matches zsh's `HISTORY_IGNORE`, the pattern that keeps commands out of `~/.zsh_history`. A `zshaddhistory` function that keeps a line out of zsh's history does not keep it out of ctrlrsearch's: put the pattern in `HISTORY_IGNORE` instead. One that got in by accident, say with a password in it, goes out again with `Ctrl-X`, pressed twice, in the picker. That overwrites it in the file as well. zsh has its own copy, in `~/.zsh_history` and in the memory of open shells, which `Ctrl-X` does not reach.

## Storage

One SQLite file, `~/.local/share/ctrlrsearch/history.db` (`$XDG_DATA_HOME` is respected; `$CTRLRSEARCH_DB` names another file, by its absolute path), readable by its owner only:

```sql
CREATE TABLE history (
    id        TEXT PRIMARY KEY,  -- UUID, 32 hex digits
    timestamp INTEGER NOT NULL,  -- start, ns since the Unix epoch
    duration  INTEGER NOT NULL,  -- ns; -1 while running
    exit      INTEGER NOT NULL,  -- exit status; -1 while running
    command   TEXT NOT NULL,
    cwd       TEXT NOT NULL,
    session   TEXT NOT NULL,     -- one id per shell
    hostname  TEXT NOT NULL      -- host:user
);
```

There is no command to list or export the history, because `sqlite3` does that:

```sh
sqlite3 ~/.local/share/ctrlrsearch/history.db \
  "select datetime(timestamp / 1e9, 'unixepoch', 'localtime'), command from history order by timestamp desc limit 20"
```

The one setting is `CTRLRSEARCH_HEIGHT`, the number of lines the picker takes (20).

## No network

ctrlrsearch has no feature that needs a network, and cannot reach one. Its dependencies include no HTTP, TLS or DNS crate, and the binary does not import `socket`, `connect` or `getaddrinfo`, the calls a program needs to talk to another machine. Tests check both, and so can you:

```sh
nm -u "$(which ctrlrsearch)" | grep -E 'socket|connect|getaddrinfo'   # prints only socketpair; on Linux: nm -D -u
```

## Not included

Sync, shells other than zsh, statistics, themes, a config file.

## Uninstall

Take the `eval "$(ctrlrsearch init zsh)"` line out of `~/.zshrc` and close the terminals that loaded it, then:

```sh
brew uninstall ctrlrsearch          # or: cargo uninstall ctrlrsearch
rm -rf ~/.local/share/ctrlrsearch   # the history
```

zsh's own history, in `~/.zsh_history`, is as complete as if ctrlrsearch had never been there.

## Development

```sh
cargo test
```

runs the unit tests, the tests of the binary, and end-to-end tests that drive a real zsh inside `tmux` (each with its own tmux server and home directory; skipped where `tmux` or `zsh` is missing, unless `CI` is set).

```sh
cargo test --release -- --ignored --nocapture timings   # a 150,000-entry history: load and search times
vhs demo/demo.tape                                      # re-render the demo, from the repository's root
scripts/ship.sh --dry-run                               # build the release and its Homebrew formula, push nothing
```

On a 150,000-entry history with 47,000 distinct commands, an Apple Silicon Mac opens the picker in about 50 ms and answers a keystroke in 2 to 6 ms.

## License

MIT
