#!/usr/bin/env python3
"""Fail when a long browser session accumulates resources.

Each cycle deletes one file and rescans, which starts and joins every worker
and reopens every directory. Descriptors, threads and memory are sampled after
a warm-up and again at the end. The terminal mode and the temporary directory
are checked once rdu has exited.
"""

import os
import re
import sys
import tempfile

from terminal import Session

WARMUP = 20
CYCLES = 120
SPARE = 40
# A leaked descriptor, thread or tree repeats every cycle. This allows for
# allocator drift but not for one scanned tree (about 300 KiB) per cycle.
MAX_GROWTH_KIB = 4096


def sample(pid):
    status = open(f"/proc/{pid}/status").read()
    return {
        "descriptors": len(os.listdir(f"/proc/{pid}/fd")),
        "threads": len(os.listdir(f"/proc/{pid}/task")),
        "KiB": int(re.search(r"VmRSS:\s+(\d+)", status)[1]),
    }


def make_tree(root):
    for directory in range(20):
        os.makedirs(f"{root}/dir{directory:02}")
        for file in range(200):
            open(f"{root}/dir{directory:02}/file{file:03}", "w").close()
    # Larger than any directory, so these come first. A screenful must remain at
    # the end: closing a dialog only redraws the rows it covered.
    for index in range(CYCLES + SPARE):
        with open(f"{root}/victim{index:03}", "wb") as file:
            file.write(b"\1" * 65536)


def main():
    binary = os.path.abspath(sys.argv[1])
    problems = []
    with (
        tempfile.TemporaryDirectory(prefix="rdu-leaks-") as root,
        tempfile.TemporaryDirectory(prefix="rdu-tmp-") as scratch,
    ):
        make_tree(root)
        # One arena keeps memory comparable between cycles.
        session = Session([binary, root], {"TMPDIR": scratch, "MALLOC_ARENA_MAX": "1"})
        session.wait_for(b"victim")
        for cycle in range(1, CYCLES + 1):
            session.send(b"gdx")
            session.wait_for(b"PERMANENT")
            session.send(b"DELETE\r")
            # Only changed cells are drawn, so wait for a word that is new here.
            session.wait_for(b"closes")
            if cycle == WARMUP:
                before = sample(session.pid)
            if cycle == CYCLES:
                after = sample(session.pid)
            session.send(b" ")
            session.wait_for(b"victim")
        session.send(b"q")
        code = session.finish()

        left = sum(name.startswith("victim") for name in os.listdir(root))
        if code or left != SPARE:
            problems.append(f"session failed: exit {code}, {left} files left instead of {SPARE}")
        if os.listdir(scratch):
            problems.append(f"temporary files left behind: {os.listdir(scratch)}")
        if session.final_mode != session.initial_mode:
            problems.append("terminal mode not restored")

    cycles = CYCLES - WARMUP
    print(f"over {cycles} delete-and-rescan cycles: {before} -> {after}")
    for resource in ("descriptors", "threads"):
        if after[resource] > before[resource]:
            problems.append(f"{resource} leaked: {before[resource]} -> {after[resource]}")
    if after["KiB"] - before["KiB"] > MAX_GROWTH_KIB:
        problems.append(f"memory grew from {before['KiB']} to {after['KiB']} KiB")
    if problems:
        sys.exit("\n".join(problems))
    print("no leaks found")


if __name__ == "__main__":
    main()
