#!/usr/bin/env python3
"""Checks commit messages (Conventional Commits) and the version (SemVer).

  conventions.py message FILE         the message being committed (Git hook)
  conventions.py title TEXT           a pull request title
  conventions.py commits BASE [HEAD]  every commit in BASE..HEAD, except merges
  conventions.py version [TAG]        the version in Cargo.toml, and TAG if given
"""

import re
import subprocess
import sys

TYPES = "build chore ci docs feat fix perf refactor revert style test".split()
HEADER = re.compile(rf"({'|'.join(TYPES)})(\([a-z0-9][a-z0-9._/-]*\))?(!)?: \S.*")
BREAKING = re.compile(r"^BREAKING[ -]CHANGE: \S", re.MULTILINE)
NUMBER = r"(0|[1-9]\d*)"
IDENTIFIER = r"(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)"
# Build metadata is refused: package repositories and image tags reject "+".
SEMVER = re.compile(
    rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-({IDENTIFIER}(?:\.{IDENTIFIER})*))?", re.ASCII
)
LEVELS = ["patch", "minor", "major"]


def git(*arguments):
    return subprocess.run(
        ["git", *arguments], check=True, stdout=subprocess.PIPE, text=True
    ).stdout


def message_error(message):
    """Returns why the message is not a Conventional Commit, or None."""
    header, _, rest = message.strip().partition("\n")
    if not HEADER.fullmatch(header):
        return f"expected 'type(scope): description', with a type in: {', '.join(TYPES)}"
    if rest and not rest.startswith("\n"):
        return "expected an empty line after the first one"
    return None


def parse(version):
    """Returns a key that sorts like SemVer, or None for an invalid version."""
    match = SEMVER.fullmatch(version)
    if not match:
        return None
    pre = match[4].split(".") if match[4] else []
    # Numbers sort before words, and a pre-release before its release.
    key = [(0, int(i), "") if i.isdigit() else (1, 0, i) for i in pre]
    return tuple(int(match[i]) for i in (1, 2, 3)), not pre, key


def level(messages, major):
    """Returns the smallest bump that these commits allow, as an index in LEVELS."""
    result = 0
    for message in messages:
        header = HEADER.match(message)
        if (header and header[3]) or BREAKING.search(message):
            # Before 1.0.0, a breaking change increases the minor version.
            result = max(result, 2 if major else 1)
        elif header and header[1] == "feat":
            result = max(result, 1)
    return result


def version_error(version, tags, messages):
    """Checks a version against the earlier release tags and the commits since
    the last stable one. Returns what is wrong, or None."""
    current = parse(version)
    if not current:
        return f"{version} is not a semantic version"
    released = sorted(key for key in (parse(tag[1:]) for tag in tags) if key)
    stable = [key[0] for key in released if key[1]]
    if not stable:
        return "no release tag found; run: git fetch --tags"
    if current == released[-1]:
        return None
    if current < released[-1]:
        return f"{version} is lower than the last release"
    major, minor, patch = stable[-1]
    successors = [(major, minor, patch + 1), (major, minor + 1, 0), (major + 1, 0, 0)]
    allowed = successors[level(messages, major) :]
    if current[0] not in allowed:
        names = " or ".join(".".join(map(str, core)) for core in allowed)
        return f"{version} does not match the commits since the last release; expected {names}"
    return None


def cargo_version():
    with open("Cargo.toml") as file:
        version = re.search(r'^version = "(.*)"$', file.read(), re.MULTILINE)[1]
    with open("Cargo.lock") as file:
        locked = re.search(r'^name = "rdu"\nversion = "(.*)"$', file.read(), re.MULTILINE)[1]
    if version != locked:
        sys.exit(f"Cargo.toml has version {version}, but Cargo.lock has {locked}")
    return version


def check_version(tag):
    version = cargo_version()
    if tag and tag != f"v{version}":
        sys.exit(f"tag {tag} does not match version {version} in Cargo.toml")
    tags = [t for t in git("tag", "--merged", "HEAD", "--list", "v*").split() if t != tag]
    stable = [t for t in tags if (parse(t[1:]) or (0, False))[1]]
    messages = []
    if stable:
        last = max(stable, key=lambda t: parse(t[1:]))
        messages = git("log", "-z", "--format=%B", f"{last}..HEAD").split("\0")
    error = version_error(version, tags, messages)
    if error:
        sys.exit(error)
    print(f"version {version} is valid")


def check_messages(messages):
    """Takes (name, message) pairs."""
    errors = 0
    for name, message in messages:
        error = message_error(message)
        if error:
            errors += 1
            print(f"{name}: {message.strip().splitlines()[:1]}\n  {error}", file=sys.stderr)
    if errors:
        sys.exit(f"{errors} invalid message(s); see https://www.conventionalcommits.org")


def main():
    command, *arguments = sys.argv[1:] or [""]
    if command == "message" and len(arguments) == 1:
        with open(arguments[0]) as file:
            message = "".join(line for line in file if not line.startswith("#"))
        # Git writes these; CI refuses fixups that were not squashed.
        if not message.startswith(("Merge ", "fixup! ", "squash! ", "amend! ")):
            check_messages([("commit message", message)])
    elif command == "title" and len(arguments) == 1:
        check_messages([("pull request title", arguments[0])])
    elif command == "commits" and len(arguments) in (1, 2):
        commits = "..".join((arguments + ["HEAD"])[:2])
        log = git("log", "-z", "--no-merges", "--format=%h%n%B", commits)
        check_messages(entry.split("\n", 1) for entry in log.split("\0") if entry)
    elif command == "version" and len(arguments) <= 1:
        check_version(arguments[0] if arguments else None)
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
