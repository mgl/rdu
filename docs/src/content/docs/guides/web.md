---
title: The web view
description: See a whole directory at once, as a map in your web browser.
---

```sh
rdu --web ~
```

rdu scans the directory, then opens a page in your web browser. Every file and
folder is a rectangle, as large as the space it takes. The page works until you
press `Ctrl-C` in the terminal.

![A developer's home directory drawn as a map, next to the list of its folders](../../../../../assets/web.png)

If no browser opens, copy the address that rdu prints. `BROWSER` chooses another
browser: `BROWSER=firefox rdu --web ~`.

## Read the map

- Bright rectangles are files, pale ones are folders too small to be opened on the
  map. Their color is the type of file that takes the most space.
- The bar at the top gives the share of each type. Select a type to see only where
  it is.
- Striped rectangles group entries that are too small to be drawn.

Click a folder to open it, and a file to see its full path.

## Browse the tree

Beside the map, **Tree** lists the same folder, largest first. The arrow of a folder
unfolds it in place, so that several can be compared. Percentages are shares of the
folder around. What you point at on one side is outlined on the other.

**Largest files** lists the 200 largest files below the current folder.

| Key | Action |
| --- | --- |
| `↑`, `↓` | Move in the tree |
| `→` | Unfold the selected folder |
| `←` | Fold it, or go to the folder around |
| `Enter` | Open the selected folder on the map |
| `Backspace` | Return to the parent folder |
| `Esc` | Close the details of a file |

The type of a file comes from its extension. Files without a known one count as
binaries in folders such as `bin` and `target`.

## Under WSL

The page opens in your Windows browser. This relies on the forwarding of `localhost`
between Windows and WSL 2, which is
[on by default](https://learn.microsoft.com/en-us/windows/wsl/wsl-config).

## On a server

The page is only served to the machine that runs rdu. To see a server from your own
computer, scan it there and open the [report](/rdu/guides/reports/) here:

```sh
ssh server rdu -o - /srv >server.json
rdu --web -f server.json
```

The same applies to the container, whose `localhost` is not yours.

## What the page can do

It can only read the scan: nothing can be deleted from it, and files are never
opened. rdu listens on `localhost` only. The address contains a random token that
changes every time, and requests from other sites are refused. Keep the address to
yourself, since it gives access to the names of your files. If rdu is what started
your browser, other users of the machine can read the address in the list of
processes. It is worthless once rdu has stopped.
