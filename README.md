# rdu

**See what fills your disk.** rdu is a fast disk usage analyzer for Linux, with an
interactive terminal browser and output made for scripts.

[![CI](https://github.com/mgl/rdu/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/mgl/rdu/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/mgl/rdu)](https://github.com/mgl/rdu/releases/latest)
[![License: MIT](https://img.shields.io/github/license/mgl/rdu)](LICENSE)

**[Documentation](https://mgl.github.io/rdu/)** ·
[Installation](https://mgl.github.io/rdu/installation/) ·
[Options](https://mgl.github.io/rdu/reference/options/) ·
[Benchmarks](https://mgl.github.io/rdu/benchmarks/)

![rdu browsing a workspace: directories sorted by size, two of them marked, and the deletion review](assets/demo.gif)

## Features

- **Fast.** Directories are scanned in parallel, with several workers per core.
- **Interactive.** Browse, sort and filter by name without leaving the terminal.
- **Visual.** `--web` draws the whole directory as a map in your web browser.
- **Careful with your files.** Mark what you want to delete, review the full paths,
  then type `DELETE` to confirm.
- **Accurate.** Sizes are allocated blocks, as in `du`, and hard links count once.
- **Scriptable.** Plain text when piped, and JSON reports compatible with
  [gdu](https://github.com/dundee/gdu).
- **Easy to install.** One static binary for x86-64 and ARM64.

## Install

On Debian, Ubuntu and Mint:

```sh
sudo install -d -m 755 /etc/apt/keyrings
curl -fsSL https://mgl.github.io/rdu/rdu.asc | sudo tee /etc/apt/keyrings/rdu.asc >/dev/null
echo "deb [signed-by=/etc/apt/keyrings/rdu.asc] https://mgl.github.io/rdu/apt stable main" |
  sudo tee /etc/apt/sources.list.d/rdu.list >/dev/null
sudo apt update && sudo apt install rdu
```

[Fedora, Rocky Linux and AlmaLinux](https://mgl.github.io/rdu/installation/#packages) ·
[static binary](https://mgl.github.io/rdu/installation/#static-binary) ·
[container](https://mgl.github.io/rdu/installation/#container) ·
[from source](https://mgl.github.io/rdu/installation/#from-source)

The [installation page](https://mgl.github.io/rdu/installation/#check-the-signing-key)
gives the fingerprint of the signing key.

## Use

```sh
rdu ~                          # browse a directory
rdu --web ~                    # see it as a map in a web browser
rdu -n --top 20 ~              # print the 20 largest files
rdu -n --depth 2 /var          # print directory totals, two levels deep
rdu -i target,node_modules .   # skip some directories
rdu -o report.json ~           # save a scan, to open later with -f
```

In the browser, move with the arrow keys and press `?` to see the others.
The [quick start](https://mgl.github.io/rdu/quick-start/) covers the rest.

## Performance

The [benchmarks](https://mgl.github.io/rdu/benchmarks/) compare rdu with `du`,
`diskus`, `dua`, `dust`, `gdu` and `pdu` on trees of up to a million files.
You can reproduce them with the scripts in this repository.

## Contributing

Bug reports and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md)
describes the checks and the tools.

## License

[MIT](LICENSE)
