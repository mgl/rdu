#!/usr/bin/env python3
"""Fail when HEAD is slower or hungrier than BASE.

Both binaries run on the same machine in alternation, so the speed of the
runner cancels out. A scenario fails only when the fastest and the median run
are both over the limit, and a second, longer measurement confirms it.
"""

import argparse
import os
import statistics
import subprocess
import sys
import tempfile
import time

from terminal import Session

# Differences below these are timer and allocator noise, whatever the ratio.
MIN_SECONDS = 0.004
MIN_KIB = 2048


def make_fixtures(root):
    """Creates small versions of the layouts that have different hot paths."""
    for name in ("tree", "linked"):
        for directory in range(1000):
            path = f"{root}/{name}/dir{directory:04}"
            os.makedirs(path)
            for file in range(40):
                open(f"{path}/file{file:02}", "w").close()
    # One hard link is enough to leave the parallel-only path.
    os.link(f"{root}/linked/dir0000/file00", f"{root}/linked/dir0000/link")
    os.mkdir(f"{root}/flat")
    for file in range(50_000):
        open(f"{root}/flat/file{file:05}", "w").close()


def scenarios(root):
    report = f"{root}/flat.json"
    return {
        "summary (-s)": ["-n", "-s", f"{root}/tree"],
        "listing": ["-n", f"{root}/tree"],
        "listing, one hard link": ["-n", f"{root}/linked"],
        "listing, one worker": ["-n", "--sequential", f"{root}/tree"],
        "largest files, 50k in one directory": ["-n", "--top", "20", f"{root}/flat"],
        "JSON export": ["-o", "/dev/null", f"{root}/tree"],
        "JSON import": ["-n", "-f", report],
        "browser, 6 keys in 50k entries": ["-f", report],
    }


def run(binary, name, args, scratch):
    """Returns `(seconds, peak KiB)` for one run."""
    # A child of this process would inherit Python's peak; GNU time is small.
    peak = f"{scratch}/peak"
    command = ["/usr/bin/time", "-q", "-f", "%M", "-o", peak, binary, *args]
    if name.startswith("browser"):
        session = Session(command)
        session.wait_for(b"file")
        start = time.perf_counter()
        session.send(b"jjjknnq")
        code = session.finish()
    else:
        start = time.perf_counter()
        code = subprocess.run(command, stdout=subprocess.DEVNULL).returncode
    seconds = time.perf_counter() - start
    if code:
        sys.exit(f"{binary} {' '.join(args)}: exit {code}")
    return seconds, int(open(peak).read())


def measure(binaries, name, args, budget, scratch):
    """Alternates both binaries for about `budget` seconds, at least 7 rounds."""
    samples = {side: [] for side in binaries}
    for binary in binaries.values():
        run(binary, name, args, scratch)
    deadline = time.monotonic() + budget
    rounds = 0
    while rounds < 7 or (time.monotonic() < deadline and rounds < 60):
        order = list(binaries) if rounds % 2 else list(reversed(binaries))
        for side in order:
            samples[side].append(run(binaries[side], name, args, scratch))
        rounds += 1
    return samples


def compare(samples, limit):
    base, head = samples["base"], samples["head"]
    rows, failed = [], []
    for metric, index, noise in (("time", 0, MIN_SECONDS), ("memory", 1, MIN_KIB)):
        before = [sample[index] for sample in base]
        after = [sample[index] for sample in head]
        fastest = min(after) / min(before)
        median = statistics.median(after) / statistics.median(before)
        rows.append((statistics.median(before), statistics.median(after), min(fastest, median)))
        if min(fastest, median) > limit and min(after) - min(before) > noise:
            failed.append(metric)
    return rows, failed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("head")
    parser.add_argument("--limit", type=float, default=1.25, help="allowed ratio (default: 1.25)")
    parser.add_argument("--budget", type=float, default=4, help="seconds per scenario (default: 4)")
    options = parser.parse_args()
    binaries = {"base": os.path.abspath(options.base), "head": os.path.abspath(options.head)}

    lines = [
        "### Performance: head compared with base",
        "",
        "| Scenario | Base | Head | Time | Base RSS | Head RSS | Memory | |",
        "|:--|--:|--:|--:|--:|--:|--:|:--|",
    ]
    failures = []
    with tempfile.TemporaryDirectory(prefix="rdu-perf-") as root:
        make_fixtures(root)
        # Base writes the report, so both sides read the same bytes.
        report = [binaries["base"], "-o", f"{root}/flat.json", f"{root}/flat"]
        subprocess.run(report, check=True)
        for name, args in scenarios(root).items():
            rows, failed = compare(measure(binaries, name, args, options.budget, root), options.limit)
            if failed:
                print(f"{name}: over the limit, measuring again", file=sys.stderr)
                again = measure(binaries, name, args, options.budget * 3, root)
                rows, confirmed = compare(again, options.limit)
                failed = [metric for metric in failed if metric in confirmed]
            (t0, t1, time_ratio), (m0, m1, memory_ratio) = rows
            verdict = f"**{' and '.join(failed)} regression**" if failed else "ok"
            lines.append(
                f"| {name} | {t0 * 1000:.1f} ms | {t1 * 1000:.1f} ms | {time_ratio:.2f}x "
                f"| {m0 / 1024:.1f} MiB | {m1 / 1024:.1f} MiB | {memory_ratio:.2f}x | {verdict} |"
            )
            failures += [f"{name}: {metric}" for metric in failed]
    lines += ["", f"Limit: {options.limit:.2f}x, confirmed by a second measurement."]
    print("\n".join(lines))
    if failures:
        sys.exit("performance regressions: " + "; ".join(failures))


if __name__ == "__main__":
    main()
