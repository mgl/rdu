#!/usr/bin/env python3
"""Checks that the CI gates fail when they should."""

import contextlib
import io
import json
import os
import sys
import tempfile

import mutants_gate
import perf_compare


def mutant(summary, name):
    return {"summary": summary, "scenario": {"Mutant": {"name": name}}}


def gate(outcomes, accepted):
    """Returns the gate's exit message, or None when it passes."""
    with tempfile.TemporaryDirectory() as root:
        path = os.path.join(root, "outcomes.json")
        with open(path, "w") as file:
            json.dump({"outcomes": outcomes}, file)
        mutants_gate.BASELINE = os.path.join(root, "baseline.txt")
        with open(mutants_gate.BASELINE, "w") as file:
            file.write("# comment\n" + "".join(f"{name}\n" for name in accepted))
        sys.argv = ["mutants_gate.py", path]
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                mutants_gate.main()
        except SystemExit as exit:
            return str(exit.code)
    return None


def test_mutants():
    missed = mutant("MissedMutant", "src/a.rs:10:5: replace f -> bool with true")
    again = mutant("MissedMutant", "src/a.rs:20:9: replace f -> bool with true")
    caught = mutant("CaughtMutant", "src/a.rs:1:1: replace g -> bool with true")
    known = "src/a.rs: replace f -> bool with true"
    broken = {"summary": "Failure", "scenario": "Baseline"}

    assert gate([caught], []) is None
    assert gate([missed, caught], [known]) is None, "line numbers are ignored"
    assert gate([missed], []).startswith("1 new mutants")
    assert gate([missed, again], [known]).startswith("1 new mutants")
    assert "without any mutation" in gate([broken], [])


def test_performance():
    def failed(base, head):
        return perf_compare.compare({"base": base, "head": head}, 1.25)[1]

    base = [(0.100, 10_000), (0.110, 10_000), (0.120, 10_000)]
    assert failed(base, base) == []
    assert failed(base, [(1.5 * t, m) for t, m in base]) == ["time"]
    assert failed(base, [(t, 2 * m) for t, m in base]) == ["memory"]
    # One undisturbed run is enough to clear a noisy series.
    assert failed(base, [(0.101, 10_000), (0.300, 10_000), (0.300, 10_000)]) == []
    # Ratios of tiny durations are noise.
    assert failed([(0.001, 100)] * 3, [(0.003, 300)] * 3) == []


if __name__ == "__main__":
    test_mutants()
    test_performance()
    print("gate tests passed")
