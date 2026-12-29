---
title: Benchmarks
description: Scan times of rdu and seven other disk usage tools, and how to reproduce them.
---

Scanner-only wall-clock times on 8-core WSL2, with output discarded.
Percentages are relative to `rdu`; results depend on hardware, filesystem,
directory layout, and cache state.

## Warm cache

`rdu` v0.1.4, mean of 10 measured runs after 3 warmups.
Linux 7.2.2 has 100,960 entries, `flat-1m` has 1,000,001, and `wide-400k`
has 500,001.

| Tool | Linux 7.2.2 | `flat-1m` | `wide-400k` |
| --- | ---: | ---: | ---: |
| `rdu` | 73.0 ms | 673.7 ms | 397.8 ms |
| `pdu` | 94.6 ms (+30%) | 964.2 ms (+43%) | 481.1 ms (+21%) |
| `diskus` | 94.1 ms (+29%) | 998.7 ms (+48%) | 705.0 ms (+77%) |
| `dust` | 113.5 ms (+55%) | 2.010 s (+198%) | 673.2 ms (+69%) |
| `dua` | 868.7 ms (+1090%) | 12.687 s (+1783%) | 6.732 s (+1592%) |
| `du` | 572.7 ms (+684%) | 3.168 s (+370%) | 5.493 s (+1281%) |
| `ncdu` | 308.4 ms (+322%) | 2.303 s (+242%) | 2.196 s (+452%) |
| `gdu` | 189.7 ms (+160%) | 6.349 s (+843%) | 916.9 ms (+131%) |

Hyperfine flagged a slow first measured run for `dua` on `flat-1m`; it remains
included in the mean.

## Cold cache

Historical results, not rerun for `rdu` v0.1.4: 3 measured runs with
the page cache dropped before each run.

| Fixture | `rdu` | `pdu` | `diskus` | `dust` |
| --- | ---: | ---: | ---: | ---: |
| Linux 7.2.2 | 223.5 ms | 435.1 ms (+95%) | 311.8 ms (+40%) | 487.8 ms (+118%) |
| `flat-1m` | 3.261 s | 3.580 s (+10%) | 3.748 s (+15%) | 4.711 s (+44%) |
| `wide-400k` | 1.724 s | 4.088 s (+137%) | 2.596 s (+51%) | 4.329 s (+151%) |

## Reproduce

Run the warm-cache suite from a clone of the repository. Skip the first command if
the fixtures already exist. Hyperfine 2.0 requires an explicit shell for the scripts' redirections:

```sh
./scripts/make-fixtures.sh
mise exec -- bash -c '
  hyperfine() { command hyperfine --shell=sh "$@"; }
  export -f hyperfine
  ./scripts/bench-suite.sh --cache warm
'
```

Cold-cache testing was skipped to avoid clearing the host-wide page cache.
Use `--cache both` instead of `--cache warm` only when that disruption is
acceptable and cache-dropping permissions are available.
