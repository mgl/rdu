---
title: How sizes are counted
description: Disk usage and apparent size, hard links, symlinks, filesystems and incomplete scans.
---

## Disk usage and apparent size

By default, rdu reports the blocks that files and directories occupy on disk, as
`du` does. `-a` reports the apparent size, which is the length of each file. The
two differ most for sparse files, whose length can far exceed the space they use.

```sh
rdu -n ~        # space used on disk
rdu -n -a ~     # length of the files
```

With an extension or time filter, only the matching files are counted, without the
blocks of the directories.

## Units

| Option | Units |
| --- | --- |
| Default | KiB, MiB, GiB |
| `--si` | kB, MB, GB |
| `-k` | Every value in KiB, or in kB with `--si` |
| `--no-prefix` | Raw bytes |

`-C` adds the number of items in each directory.

## Links and filesystems

- A file with several hard links is counted once.
- A symlink counts for itself, not for its target. `-L` counts the target when it
  is a file. Symlinks to directories are never followed, except the scan root.
- `-x` stays on the filesystem of the scan root.

## Incomplete scans

Paths that cannot be read, files with invalid size metadata, and directories nested
more than 16,384 levels deep are skipped and flagged. rdu never replaces a missing
size with an estimate. It still shows everything else, then exits with a failure
status, so scripts can tell.

## Flags

The character before a size marks a special entry, in the browser and in text
output:

| Flag | Meaning |
| --- | --- |
| `!` | The directory could not be read |
| `.` | Something inside the directory could not be read |
| `e` | Empty directory |
| `@` | Not a regular file, such as a symlink or a socket |
| `H` | Hard link to a file that was already counted |

## Workers

rdu uses several workers per core, because a scan spends most of its time waiting
for metadata. `-m N` limits them. `--sequential` uses a single one, which can be
better on rotating disks.

```sh
rdu -m 8 ~
rdu --sequential /mnt/hdd
```
