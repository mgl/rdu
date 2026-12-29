---
title: JSON reports
description: Save a scan as JSON, then browse or print it without scanning again.
---

`-o` saves a scan and `-f` loads it. A loaded report can be browsed or printed like
a live scan, but it is read-only.

```sh
rdu -o report.json ~
rdu -f report.json
rdu -n --depth 2 -f report.json
```

Use `-` for stdout or stdin. This scans a server and browses the result locally:

```sh
ssh server rdu -o - /srv >server.json
rdu -f server.json
```

With `-f`, the filters and scanner options have no effect. Display and output
options still apply.

## Format

The format is compatible with [gdu](https://github.com/dundee/gdu), so each tool
can read the reports of the other.

`--output-attrs` keeps only some attributes, for smaller files. `name` is always
included. Sizes that were left out are shown as zero when the report is loaded.

```sh
rdu -o sizes.json --output-attrs name,asize,dsize ~
```

| Attribute | Content |
| --- | --- |
| `name` | Name of the entry |
| `asize` | Apparent size, in bytes |
| `dsize` | Disk usage, in bytes |
| `items` | Number of items |
| `mtime` | Modification time, as a Unix timestamp |
| `notreg` | Whether the entry is not a regular file |
