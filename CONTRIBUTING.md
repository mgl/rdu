# Contributing

[`rust-toolchain.toml`](rust-toolchain.toml) pins the toolchain and components
used locally and in CI.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --release --locked
shellcheck scripts/*.sh
bash scripts/test.sh
```

Mise equivalents: `mise run fmt-check`, `mise run lint`, `mise run test`, and
`mise run scripts-check`. CI runs checks separately from release-build benchmarks.

Benchmark scripts rebuild in release mode before measuring.
`scripts/perf.sh --binary FILE` measures an existing binary instead.
[`mise.toml`](mise.toml) pins optional tools, such as `cargo:hyperfine`.
Cold-cache runs drop the host page cache and require passwordless sudo or
`RDU_DROP_CACHES_CMD`.

## Documentation

The [documentation site](https://mgl.github.io/rdu/) is built with
[Starlight](https://starlight.astro.build) from `docs/`. It needs Node.js 22.23.4
or newer:

```sh
cd docs
npm ci
npm run dev      # local preview
npm run build    # also checks internal links
```

The options page is generated from `src/main.rs`. A test fails when it is out of
date; update it with:

```sh
UPDATE_DOCS=1 cargo test options_page
```

The benchmark charts are drawn from `docs/src/data/benchmarks.json`: mean times and
standard deviations are in milliseconds, and the page computes the ratios.

`scripts/demo.sh` records the images in `assets/` from the real program.

Changes to `docs/` and `assets/` are published when they reach `main`. The
published site also contains the package repository of the `gh-pages` branch, which
only releases modify.
