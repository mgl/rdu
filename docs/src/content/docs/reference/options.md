---
title: Options
description: Every command-line option of rdu.
editUrl: false
---

<!-- Generated from src/main.rs: UPDATE_DOCS=1 cargo test options_page -->

```text
rdu [OPTIONS] [PATH]
```

## `<PATH>`

Directory to analyze.

Default: `.`

## `-a, --show-apparent-size`

Show apparent size instead of disk usage.

## `-C, --show-item-count`

Show the number of items in each directory.

## `-s, --summarize`

Print only the total for the given path.

Cannot be combined with `--top` or `--depth`.

## `-t, --top <N>`

Show only the largest N files anywhere in the tree.

Cannot be combined with `--summarize` or `--depth`.

## `--depth <N>`

Show the directory structure down to this depth.

Cannot be combined with `--summarize` or `--top`.

## `--reverse-sort`

List smallest first.

## `-c, --no-color`

Do not colorize the output.

## `--si`

Use decimal SI prefixes (kB, MB) instead of binary ones (KiB, MiB).

Cannot be combined with `--no-prefix`.

## `--no-prefix`

Print raw byte counts with no unit.

Cannot be combined with `--si` or `--show-in-kib`.

## `-k, --show-in-kib`

Report every size in KiB (or kB with `--si`).

Cannot be combined with `--no-prefix`.

## `-p, --no-progress`

Do not show scan progress.

## `-H, --no-hidden`

Ignore hidden directories (those beginning with a dot).

## `-i, --ignore-dirs <PATHS>`

Paths to ignore.

## `-I, --ignore-dirs-pattern <PATTERNS>`

Regular expressions matching paths to ignore.

Separate patterns with commas. Commas inside brackets, such as `{1,3}`, or after a backslash belong to the pattern.

## `-X, --ignore-from <FILE>`

Read ignore patterns from a file, one per line.

## `-T, --type <TYPES>`

Count only these file types, e.g. `--type` yaml,json.

Cannot be combined with `--exclude-type`.

## `-E, --exclude-type <TYPES>`

Skip these file types.

Cannot be combined with `--type`.

## `-L, --follow-symlinks`

Report the size of a file symlink's target; directory symlinks are not followed.

## `-x, --no-cross`

Do not cross filesystem boundaries.

## `--since <WHEN>`

Count only files modified at or after this RFC 3339 timestamp or date.

## `--until <WHEN>`

Count only files modified at or before this RFC 3339 timestamp or date.

## `--max-age <DURATION>`

Count only files no older than this, e.g. 7d, 2h30m.

## `--min-age <DURATION>`

Count only files at least this old, e.g. 30d, 1w.

## `-o, --output-file <FILE>`

Write the analysis to a JSON file, or to stdout with `-`.

## `--output-attrs <ATTRS>`

Export only these attributes: name, asize, dsize, items, mtime, notreg.

## `-f, --input-file <FILE>`

Read a previous analysis from a JSON file, or from stdin with `-`.

## `-m, --max-cores <N>`

Use at most this many cores.

Cannot be combined with `--sequential`.

## `--sequential`

Scan with a single thread, for rotating disks.

Cannot be combined with `--max-cores`.

## `-n, --non-interactive`

Print to stdout instead of opening the browser.

## `-h, --help`

Print help (see a summary with `-h`).

## `-V, --version`

Print version.
