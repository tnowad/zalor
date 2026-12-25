"""Sum up a `cargo --timings` report: the slowest units, and what the test programs cost.

usage: cargo-timings.py target/cargo-timings/cargo-timing.html
"""
import json
import re
import sys

with open(sys.argv[1], encoding="utf-8") as report:
    html = report.read()
found = re.search(r"const UNIT_DATA = (\[.*?\]);\s*$", html, re.S | re.M)
if not found:
    sys.exit("no unit data in the report")
units = json.loads(found.group(1))


def label(unit):
    return f"{unit['name']} {unit.get('target', '')}".strip()


print(f"{len(units)} units, {sum(u['duration'] for u in units):.0f} unit-seconds")
for unit in sorted(units, key=lambda u: -u["duration"])[:25]:
    print(f"  {unit['duration']:7.1f}s from {unit['start']:7.1f}s  {label(unit)}")
for kind, marks in (("integration test programs", ['"test" (test)']),
                    ("unit test programs", ['"lib" (test)', '"bin" (test)'])):
    chosen = [u for u in units if any(m in u.get("target", "") for m in marks)]
    print(f"{kind}: {len(chosen)}, {sum(u['duration'] for u in chosen):.0f} unit-seconds")
