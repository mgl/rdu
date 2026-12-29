---
title: The browser
description: Keys to navigate, sort and filter in the interactive browser.
---

`rdu PATH` opens the browser when stdout is a terminal. Each line shows the size
of an entry, its share of the largest entry in the directory, the number of items
it contains and its name. The header gives the totals of the current directory and
the sort order.

![A workspace sorted by size, with the target directory selected](../../../../../assets/browser.png)

## Move

| Key | Action |
| --- | --- |
| `↑` or `k`, `↓` or `j` | Move the selection |
| `Page Up`, `Page Down` | Move ten entries |
| `g` or `Home`, `G` or `End` | Jump to the first or last entry |
| `→`, `l` or `Enter` | Enter the selected directory |
| `←` or `h` | Return to the parent directory |

## Sort and filter

| Key | Action |
| --- | --- |
| `s` | Sort by size |
| `n` | Sort by name |
| `C` | Sort by item count |
| `m` | Sort by modification time |
| `a` | Switch between disk usage and apparent size |
| `/` | Filter names: `Enter` keeps the filter, `Esc` clears it |

Press a sort key again to reverse the order.

## Delete

| Key | Action |
| --- | --- |
| `d` or `Delete` | Mark or unmark the selected entry |
| `x` | Review the marked entries, then delete them |
| `u` | Clear all marks |

Read [Deleting files](/rdu/guides/deleting/) first: deletion is permanent.

## Help and quit

| Key | Action |
| --- | --- |
| `?` | Show the keys |
| `q` or `Ctrl-C` | Quit, after a review if entries are marked |
