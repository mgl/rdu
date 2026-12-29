#!/usr/bin/env python3
"""Fail when a mutant survives that is not in the accepted baseline.

    mutants_gate.py [--update] OUTCOMES.json...

Reads one or more cargo-mutants `outcomes.json` files (one per shard). Mutants
are compared by file, function and change, without line numbers, so unrelated
edits do not move them. `--update` rewrites the baseline from a full run.
"""

import collections
import json
import os
import re
import sys

BASELINE = os.path.join(os.path.dirname(__file__), "mutants-baseline.txt")
HEADER = """\
# Mutants that no test catches yet. Shrink this list; do not add to it unless a
# mutant cannot change behavior. Regenerate from a full run's artifacts with:
#   scripts/ci/mutants_gate.py --update mutants-*/mutants.out/outcomes.json
"""


def identity(name):
    """Drops `line:column` from `src/file.rs:12:5: replace ...`."""
    return re.sub(r"^([^:]+):\d+:\d+: ", r"\1: ", name)


def load(paths):
    outcomes = []
    for path in paths:
        with open(path) as file:
            outcomes += json.load(file)["outcomes"]
    survivors = []
    counts = collections.Counter()
    for outcome in outcomes:
        if outcome["scenario"] == "Baseline":
            if outcome["summary"] != "Success":
                sys.exit("the tests fail without any mutation")
            continue
        counts[outcome["summary"]] += 1
        if outcome["summary"] == "MissedMutant":
            survivors.append(outcome["scenario"]["Mutant"]["name"])
    return survivors, counts


def main():
    arguments = sys.argv[1:]
    update = "--update" in arguments
    paths = [argument for argument in arguments if argument != "--update"]
    if not paths:
        sys.exit(__doc__)
    survivors, counts = load(paths)

    if update:
        with open(BASELINE, "w") as file:
            file.write(HEADER + "".join(f"{name}\n" for name in sorted(map(identity, survivors))))
        print(f"{len(survivors)} accepted survivors written")
        return

    with open(BASELINE) as file:
        accepted = collections.Counter(
            line.rstrip("\n") for line in file if line.strip() and not line.startswith("#")
        )
    # The same change can apply twice in one function, so count occurrences.
    new = []
    for name in survivors:
        if accepted[identity(name)]:
            accepted[identity(name)] -= 1
        else:
            new.append(name)

    viable = counts["CaughtMutant"] + counts["Timeout"] + counts["MissedMutant"]
    caught = viable - counts["MissedMutant"]
    score = f"{100 * caught / viable:.1f}%" if viable else "no viable mutants"
    print("### Mutation testing\n")
    print(f"- caught: {caught} of {viable} ({score})")
    print(f"- known survivors: {len(survivors) - len(new)}")
    print(f"- **new survivors: {len(new)}**")
    for name in new:
        print(f"  - `{name}`")
    if new:
        sys.exit(f"{len(new)} new mutants survive: add a test that fails for each of them")


if __name__ == "__main__":
    main()
