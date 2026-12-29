---
title: Quick start
description: Browse a directory, print its largest files and save a report.
---

## Browse

```sh
rdu ~
```

Entries are sorted by size, largest first. Use the arrow keys to move, `→` to
enter a directory and `←` to go back. `?` lists every key and `q` quits. Without a
path, rdu scans the current directory.

[All the keys](/rdu/guides/browser/)

## See everything at once

```sh
rdu --web ~
```

This opens a map of the directory in your web browser, where every file is as large
as the space it takes.

[The web view](/rdu/guides/web/)

## Print

rdu prints text instead of opening the browser when its output is piped or
redirected. `-n` asks for text explicitly:

```sh
rdu -n ~                   # the entries of a directory
rdu -n -s ~                # one total
rdu -n --depth 2 /var      # every directory, two levels deep
rdu -n --top 20 ~          # the 20 largest files in the tree
```

`-s`, `--depth` and `--top` choose the layout, so only one can be used at a time.
`--reverse-sort` lists the smallest entries first.

## Narrow the scan

```sh
rdu -i target,node_modules .   # skip these directories
rdu -T mp4,mkv ~               # count only these file types
rdu --min-age 1y ~             # count only files untouched for a year
rdu -x /                       # stay on one filesystem
```

[All the filters](/rdu/guides/filters/)

## Save

```sh
rdu -o report.json ~
rdu -f report.json
```

[JSON reports](/rdu/guides/reports/)
