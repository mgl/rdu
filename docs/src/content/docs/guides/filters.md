---
title: Filters
description: Skip directories, and select files by extension or modification time.
---

## Skip directories

`-i` skips exact paths. Relative paths start from the scanned directory, not from
the shell's working directory. `-H` skips directories whose name starts with a dot.

```sh
rdu -i target,node_modules .
rdu -i /var/cache /var
rdu -H ~
```

### With regular expressions

`-I` skips the directories whose complete absolute path matches a regular
expression. Start with `.*` to match at any depth.

```sh
rdu -I '.*/(target|node_modules)' .
rdu -I '.*/cache(/.*)?' ~
```

Commas separate patterns, except inside brackets, as in `{1,3}`, or after a
backslash.

`-X` reads the patterns from a file, one per line. Surrounding whitespace is
removed, and there is no comment syntax.

```text title=".rdu-ignore"
.*/target
.*/node_modules
```

```sh
rdu -X .rdu-ignore .
```

## Select file types

`-T` counts only the listed extensions, and `-E` counts everything else. Write them
without a dot; case does not matter. The two cannot be combined.

```sh
rdu -T rs,toml .
rdu -E jpg,jpeg,png ~
```

## Select by age

Time filters use the modification time of files. Several filters can be combined;
a file must match them all.

`--since` and `--until` take an RFC 3339 timestamp or a local date, which includes
the whole day:

```sh
rdu --since 2026-01-01 .
rdu --until 2026-08-31T18:00:00+02:00 .
```

`--max-age` and `--min-age` take a duration in `y`, `mo`, `w`, `d`, `h`, `m` and
`s`, from the largest unit to the smallest. Fractions such as `1.5h` are accepted, a
year is 365 days and a month is 30 days.

```sh
rdu --max-age 7d .         # modified within the last seven days
rdu --min-age 1y2mo .      # not modified for a year and two months
rdu --max-age 2h30m .
```
