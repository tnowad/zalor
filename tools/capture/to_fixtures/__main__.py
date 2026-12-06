"""CLI: python3 tools/capture/to_fixtures {convert,scan} ...

  convert SESSION_DIR [--repo ROOT] [--name NAME] [--allow-secrets] [--force] [--dry-run]
      Write test vectors under crates/*/tests/fixtures/captured/NAME/.
  scan PATH... [--needle TEXT]... [--needles-file FILE]
      Report strings that look like unredacted secrets. Exit 1 when anything is found.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from convert import CaptureError, convert, scan_paths  # noqa: E402

REPO_DEFAULT = Path(__file__).resolve().parents[3]


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="to_fixtures", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    c = sub.add_parser("convert", help="turn a capture session into fixture files")
    c.add_argument("session_dir", type=Path)
    c.add_argument("--repo", type=Path, default=REPO_DEFAULT, help="zalor checkout (default: %(default)s)")
    c.add_argument("--name", help="fixture directory name (default: session name)")
    c.add_argument("--allow-secrets", action="store_true", help="required for raw captures")
    c.add_argument("--force", action="store_true", help="overwrite a non-empty fixture directory")
    c.add_argument("--dry-run", action="store_true", help="print what would be written")
    c.add_argument("--proto-crate", default="zalo-proto")
    c.add_argument("--client-crate", default="zalo-client")
    c.add_argument("--max-per-file", type=int, default=2000)

    s = sub.add_parser("scan", help="look for leaked secrets in captures or fixtures")
    s.add_argument("paths", type=Path, nargs="+")
    s.add_argument("--needle", action="append", default=[], help="literal to search for (own phone, uid, name)")
    s.add_argument("--needles-file", type=Path, help="file with one literal per line")

    a = ap.parse_args(argv)
    try:
        if a.cmd == "convert":
            summary = convert(a.session_dir.resolve(), a.repo.resolve(), name=a.name, allow_secrets=a.allow_secrets,
                              force=a.force, dry_run=a.dry_run, proto_crate=a.proto_crate,
                              client_crate=a.client_crate, max_per_file=a.max_per_file)
            print(("DRY RUN " if a.dry_run else "") + f"mode={summary['mode']} events={summary['events']} login_steps={summary['login_steps']}")
            for d, files in summary["dirs"].items():
                print(f"  {d}/")
                for f, n in files.items():
                    print(f"    {f}: {n}")
            if summary["mode"] == "raw" and not a.dry_run:
                print("WARNING: these fixtures contain live secrets of the captured account. Log that session out "
                      "(or delete the account) before committing them.", file=sys.stderr)
            return 0
        needles = list(a.needle)
        if a.needles_file:
            needles += [l.strip() for l in a.needles_file.read_text("utf-8").splitlines() if l.strip() and not l.startswith("#")]
        report = scan_paths(a.paths, needles)
        for line in report:
            print(line)
        print(f"{len(report)} finding(s)", file=sys.stderr)
        return 1 if report else 0
    except CaptureError as e:
        print(f"error: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
