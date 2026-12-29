---
title: Deleting files
description: How marking, reviewing and confirming a deletion works, and what rdu refuses to delete.
---

:::danger[Deletion is permanent]
There is no Trash and no undo. A marked directory is removed with everything in
it, including contents hidden by a filter or unreadable during the scan.
:::

## Mark, review, confirm

1. Press `d` on each entry you want to remove. This changes nothing on disk. A red
   `D` appears next to marked entries, and next to everything inside a marked
   directory. The footer estimates the space they use.
2. Press `x` to review the full paths. `Page Up` and `Page Down` scroll the list.
3. Type `DELETE` and press `Enter`. `Esc` cancels and keeps the marks.

![The review lists the full path of two marked directories and asks for DELETE](../../../../../assets/review.png)

Quitting with marked entries opens the same review. To leave without deleting,
press `u` to clear the marks, then `q`.

Deletion and the rescan that follows run in the background; other changes wait
until they finish. If an entry cannot be deleted, rdu shows the error and keeps it
marked. Entries that were already deleted are not restored.

## What rdu refuses

- Deletion never follows symlinks and never crosses into another filesystem.
- An entry that changed identity since it was marked is refused. That includes a
  file deleted and recreated under the same name.
- The scan root cannot be marked, and a saved report cannot modify the filesystem.
- Deletion relies on the `openat2` system call, available since Linux 5.6. If the
  kernel or a sandbox does not allow it, marking fails with an error.

## Space estimates

The estimate uses allocated sizes from the scan, even while the browser shows
apparent sizes. Hard links, snapshots, shared blocks, filters and changes made
since the scan can all make the space actually freed different.
