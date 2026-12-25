#!/usr/bin/env python3
"""trunk post_build hook (apps/zalor-web/Trunk.toml): finishes the staged site.

Writes the content security policy, with the hashes of trunk's inline start script, and fills in
the service worker's version and file list. `--check` runs the tests.
"""
import base64
import hashlib
import json
import os
import pathlib
import re
import sys

CSP = (
    "default-src 'none'; "
    "script-src 'self' 'wasm-unsafe-eval'{hashes}; "
    "style-src 'self'; "
    "img-src 'self' data: blob:; "
    "media-src 'self' blob:; "
    "connect-src 'self'; "
    "manifest-src 'self'; "
    "worker-src 'self'; "
    "base-uri 'none'; "
    "form-action 'none'; "
    "object-src 'none'"
)
INLINE = re.compile(r"<script(?![^>]*\bsrc=)[^>]*>(.*?)</script>", re.S)
CHARSET = '<meta charset="utf-8" />'
# Not part of the site an offline start needs.
NOT_KEPT = {"sw.js", ".trunk-lock", ".nojekyll"}


def with_policy(html: str) -> str:
    hashes = "".join(
        " 'sha256-%s'" % base64.b64encode(hashlib.sha256(body.encode()).digest()).decode()
        for body in INLINE.findall(html)
    )
    meta = '<meta http-equiv="Content-Security-Policy" content="%s" />' % CSP.format(hashes=hashes)
    if CHARSET not in html:
        raise SystemExit("index.html has no charset line to put the policy after")
    return html.replace(CHARSET, CHARSET + "\n    " + meta, 1)


def service_worker(site: pathlib.Path, template: str) -> str:
    files = sorted(
        p.relative_to(site).as_posix()
        for p in site.rglob("*")
        if p.is_file() and p.name not in NOT_KEPT
    )
    version = hashlib.sha256(template.encode())
    for name in files:
        version.update(name.encode())
        version.update((site / name).read_bytes())
    return template.replace('"__VERSION__"', json.dumps(version.hexdigest()[:16])).replace(
        "__FILES__;", json.dumps(files) + ";"
    )


def main() -> None:
    site = pathlib.Path(os.environ["TRUNK_STAGING_DIR"])
    index = site / "index.html"
    # `trunk serve` of a debug build adds its own reload script, which a policy would block.
    if os.environ.get("TRUNK_PROFILE") != "release":
        return
    index.write_text(with_policy(index.read_text("utf-8")), "utf-8")
    worker = site / "sw.js"
    worker.write_text(service_worker(site, worker.read_text("utf-8")), "utf-8")


def check() -> None:
    import tempfile

    page = CHARSET + '<script src="a.js"></script><script type="module">x()</script>'
    out = with_policy(page)
    digest = base64.b64encode(hashlib.sha256(b"x()").digest()).decode()
    assert "'sha256-%s'" % digest in out and out.count("sha256-") == 1, out
    assert "unsafe-inline" not in out and "'unsafe-eval'" not in out
    with tempfile.TemporaryDirectory() as folder:
        site = pathlib.Path(folder)
        (site / "sw.js").write_text("unused")
        (site / "index.html").write_text("one")
        template = 'V="__VERSION__"; F=__FILES__;'
        first = service_worker(site, template)
        assert '"index.html"' in first and "sw.js" not in first, first
        (site / "index.html").write_text("two")
        assert service_worker(site, template) != first
    print("ok")


if __name__ == "__main__":
    check() if "--check" in sys.argv else main()
