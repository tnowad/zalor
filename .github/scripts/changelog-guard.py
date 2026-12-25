#!/usr/bin/env python3
"""CHANGELOG.md holds one "## Unreleased" at the top (a release commit may rename it to the
version in Cargo.toml), then every released version once, newest first, and no entry twice. A merge that mixes two sides of the file breaks one of these.

usage: changelog-guard.py [CHANGELOG [CARGO_TOML]]
"""
import re
import sys


def age(heading):
    """Larger is newer: 0.1.1-nightly.20261225.2 < 0.1.1-nightly.20261226 < 0.1.1."""
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-nightly\.(\d{8})(?:\.(\d+))?)?(?: - .*)?", heading)
    if not m:
        return None
    major, minor, patch, day, nth = m.groups()
    return (int(major), int(minor), int(patch), day is None, int(day or 0), int(nth or 0))


def problems(text, version):
    headings = re.findall(r"(?m)^## (.+?)[ \t\r]*$", text)
    found = []
    unreleased = headings.count("Unreleased")
    released = unreleased == 0 and headings[:1] == [version]
    if not released and (unreleased != 1 or headings[0] != "Unreleased"):
        found.append('there must be exactly one "## Unreleased", before every version')
    newest = None
    for heading in (h for h in headings if h != "Unreleased"):
        key = age(heading)
        if key is None:
            found.append(f'"## {heading}" is not a version')
        elif newest is not None and key >= newest:
            found.append(f'"## {heading}" is twice, or below an older version')
        newest = key or newest
    seen = set()
    for entry in re.findall(r"(?m)^- .*(?:\n  .*)*", text):
        words = " ".join(entry.split())
        if words in seen:
            found.append(f"an entry is there twice: {words[:80]}")
        seen.add(words)
    return found


if __name__ == "__main__":
    path = sys.argv[1] if len(sys.argv) > 1 else "CHANGELOG.md"
    cargo = sys.argv[2] if len(sys.argv) > 2 else "Cargo.toml"
    with open(cargo, encoding="utf-8") as file:
        version = re.search(r'(?m)^version = "([^"]+)"', file.read()).group(1)
    with open(path, encoding="utf-8") as file:
        found = problems(file.read(), version)
    for problem in found:
        print(f"{path}: {problem}")
    sys.exit(1 if found else 0)
