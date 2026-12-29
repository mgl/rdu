#!/usr/bin/env bash
# Records the images of the README and the documentation from the real program.
# Needs vhs, ttyd, ffmpeg, gifsicle and the JetBrains Mono font.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# The browser shows this path. mkdir fails if it already exists.
work=/tmp/rdu-demo
mkdir "$work"
trap 'rm -rf -- "$work"' EXIT

# Allocates a file without writing its content.
file() {
	mkdir -p "$work/workspace/$(dirname "$2")"
	fallocate -l "$1" "$work/workspace/$2"
}

file 940M target/debug/deps/libatlas.rlib
file 610M target/debug/incremental/atlas.bin
file 410M target/release/atlas
file 64M target/doc/search-index.js
file 390M node_modules/next/swc.node
file 212M node_modules/typescript/lib/tsc.js
file 96M node_modules/esbuild/bin/esbuild
file 520M datasets/tiles-2026.parquet
file 38M datasets/regions.csv
file 141M .git/objects/pack/pack-1.pack
file 72M assets/hero.mp4
file 9M assets/fonts/inter.woff2
file 3M src/generated.rs
file 184K src/main.rs
file 420K tests/fixtures.json
file 260K docs/guide.md
file 96K Cargo.lock
file 8K README.md

cargo build --release --locked --manifest-path "$root/Cargo.toml"
cd "$work"
PATH="$root/target/release:$PATH" vhs "$root/scripts/demo.tape"
gifsicle --batch -O3 --colors 64 demo.gif
mv demo.gif browser.png review.png "$root/assets/"
