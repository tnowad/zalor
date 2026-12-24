#!/usr/bin/env bash
# Checks what you changed, or everything CI checks. Prints failures only; full logs are kept in
# target/check-logs/. See CONTRIBUTING.md, "Check before you push".
#
#   scripts/check.sh              fmt, clippy and tests for the changed crates and their dependents
#   scripts/check.sh --full       everything CI runs that this machine has the tools for
#   scripts/check.sh --base REF   compare with REF instead of origin/main (or CHECK_BASE=REF)
#   scripts/check.sh --list       only say which crates would be checked
#
# CHECK_JOBS (default 4) is how many test binaries run at the same time.
command -v python3 >/dev/null || { echo "check.sh needs python3" >&2; exit 2; }
exec python3 -I - "$(cd "$(dirname "$0")/.." && pwd)" "$@" <<'PY'
import json, os, re, shutil, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor, as_completed

root, args = sys.argv[1], sys.argv[2:]
full = listing = False
base = os.environ.get("CHECK_BASE", "origin/main")
while args:
    a = args.pop(0)
    if a == "--full":
        full = True
    elif a == "--list":
        listing = True
    elif a == "--base" and args:
        base = args.pop(0)
    else:
        sys.exit("usage: scripts/check.sh [--full] [--base REF] [--list]")
os.chdir(root)
started = time.time()


def out(*cmd):
    return subprocess.run(cmd, check=True, stdout=subprocess.PIPE, text=True).stdout


meta = json.loads(out("cargo", "metadata", "--no-deps", "--format-version", "1"))
packages = {p["name"]: p for p in meta["packages"]}
dirs = {name: os.path.relpath(os.path.dirname(p["manifest_path"]), root).replace(os.sep, "/")
        for name, p in packages.items()}
logs = os.path.join(meta["target_directory"], "check-logs")
os.makedirs(logs, exist_ok=True)

# Tests that read files of a crate they do not depend on: (changed path prefix, crate to test).
READS = [
    ("apps/zalor/src/", "zalor-ui"),
    ("apps/zalor-android/", "zalor-ui"),
    ("apps/zalor-android/android/", "zalor-backend"),
    ("packaging/icons/", "zalor-ui"),
]


def affected():
    """The crates to check, or None when there is nothing to compare with (check all of them)."""
    merge_base = subprocess.run(["git", "merge-base", base, "HEAD"], stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, text=True)
    if merge_base.returncode:
        print(f"cannot compare with {base}: checking every crate")
        return None
    changed = out("git", "diff", "--name-only", "--no-renames", merge_base.stdout.strip()).split("\n")
    changed += out("git", "ls-files", "--others", "--exclude-standard").split("\n")
    hit, also = set(), set()
    for path in filter(None, changed):
        if path in ("Cargo.toml", "Cargo.lock") or path.startswith((".cargo/", "rust-toolchain", "clippy.toml")):
            return None
        hit.update(name for name, d in dirs.items() if path.startswith(d + "/"))
        also.update(name for prefix, name in READS if path.startswith(prefix))
    # And every crate that depends on a changed one, directly or not.
    while True:
        more = {name for name, p in packages.items()
                if name not in hit and any(d["name"] in hit for d in p["dependencies"])}
        if not more:
            return sorted(hit | (also & set(packages)))
        hit |= more


failed, skipped = [], []


def step(name, cmd, env=None, cwd=None):
    """Runs one command quietly; on failure shows the end of its log."""
    log = os.path.join(logs, re.sub(r"[^\w.-]+", "-", name) + ".log")
    t = time.time()
    with open(log, "w") as f:
        code = subprocess.run(cmd, stdout=f, stderr=subprocess.STDOUT, cwd=cwd,
                              env=dict(os.environ, **(env or {}))).returncode
    print(f"{'ok  ' if code == 0 else 'FAIL'} {name} ({time.time() - t:.0f}s)", flush=True)
    if code:
        failed.append(name)
        show(log)
    return code == 0


def show(log, limit=60):
    with open(log, errors="replace") as f:
        lines = f.read().rstrip().split("\n")
    if "failures:" in lines:
        lines = lines[lines.index("failures:"):]
    elif len(lines) > limit:
        lines = lines[-limit:]
    print("\n".join("    " + line for line in lines[:2 * limit]))
    print(f"    full log: {log}")


def tests(selection):
    """Builds the test binaries once, then runs several at a time (cargo runs them one by one)."""
    log = os.path.join(logs, "test-build.log")
    t = time.time()
    with open(log, "w") as f:
        build = subprocess.run(
            ["cargo", "test", *selection, "--all-targets", "--locked", "--no-run",
             "--message-format=json-render-diagnostics"], stdout=subprocess.PIPE, stderr=f, text=True)
    print(f"{'ok  ' if build.returncode == 0 else 'FAIL'} test build ({time.time() - t:.0f}s)", flush=True)
    if build.returncode:
        failed.append("test build")
        return show(log)
    bins = []
    for line in build.stdout.split("\n"):
        if not line.startswith("{"):
            continue
        m = json.loads(line)
        if m.get("reason") == "compiler-artifact" and m.get("executable") and m["profile"]["test"]:
            crate = os.path.dirname(m["manifest_path"])
            label = f"test {os.path.basename(crate)} {m['target']['name']}"
            bins.append((os.path.getsize(m["executable"]), label, m["executable"], crate))

    def run(item):
        _, label, exe, crate = item
        log = os.path.join(logs, label.replace(" ", "-") + ".log")
        with open(log, "w") as f:
            code = subprocess.run([exe, "--quiet"], cwd=crate, stdout=f, stderr=subprocess.STDOUT,
                                  env=dict(os.environ, CARGO_MANIFEST_DIR=crate)).returncode
        return label, log, code

    t, bad = time.time(), 0
    with ThreadPoolExecutor(max(1, int(os.environ.get("CHECK_JOBS", "4")))) as pool:
        # Biggest first: they are the slow ones.
        for done in as_completed([pool.submit(run, b) for b in sorted(bins, reverse=True)]):
            label, log, code = done.result()
            if code:
                bad += 1
                failed.append(label)
                print(f"FAIL {label} (exit {code})")
                show(log)
    print(f"{'FAIL' if bad else 'ok  '} {len(bins)} test binaries ({time.time() - t:.0f}s)", flush=True)


def has_doctests(name):
    for folder, _, files in os.walk(os.path.join(dirs[name], "src")):
        for file in files:
            if file.endswith(".rs"):
                with open(os.path.join(folder, file), errors="replace") as f:
                    if re.search(r"^\s*//[/!] ?```", f.read(), re.M):
                        return True
    return False


def target_installed(triple):
    if not shutil.which("rustup"):
        return False
    return triple in out("rustup", "target", "list", "--installed").split()


def clippy(name, extra):
    step(name, ["cargo", "clippy", *extra, "--all-targets", "--locked", "--message-format=short",
                "--", "-D", "warnings"])


crates = None if full else affected()
if listing:
    print("every crate" if crates is None else " ".join(crates) or "no crate")
    sys.exit(0)

step("fmt", ["cargo", "fmt", "--all", "--check"])
if crates == []:
    print(f"no crate changed against {base} (--full also checks tools and packaging)")
else:
    selection = ["--workspace"] if crates is None else [a for c in crates for a in ("-p", c)]
    print("checking " + ("every crate" if crates is None else " ".join(crates)), flush=True)
    clippy("clippy", selection)
    tests(selection)
    libs = [n for n in (crates or packages) if any("lib" in t["kind"] for t in packages[n]["targets"])
            and has_doctests(n)]
    if libs:
        step("doc tests", ["cargo", "test", "--doc", "--locked", *[a for c in libs for a in ("-p", c)]])

if full:
    lib_features = [
        ("clippy zalo-client unverified-api", ["-p", "zalo-client", "--features", "unverified-api"]),
        ("clippy zalo-client no features", ["-p", "zalo-client", "--no-default-features"]),
        ("clippy testing features", ["-p", "zalo-client", "-p", "zalo-realtime", "--features", "testing"]),
    ]
    for name, extra in lib_features:
        clippy(name, extra)
    step("rustdoc", ["cargo", "doc", "--workspace", "--no-deps", "--locked"],
         env={"RUSTDOCFLAGS": "-D warnings"})
    # --workspace --all-targets as the tests above: `-p zalor-ui` would build everything again.
    step("perf tests", ["cargo", "test", "--workspace", "--all-targets", "--locked", "perf_", "--",
                        "--ignored"])

    # CI runs the two cross checks with warnings denied: code built only there is seen nowhere else.
    deny_warnings = {"RUSTFLAGS": "-D warnings"}
    if target_installed("wasm32-unknown-unknown"):
        step("wasm check", ["cargo", "check", "-p", "zalor-web", "--target", "wasm32-unknown-unknown", "--locked"],
             env=deny_warnings)
    else:
        skipped.append("wasm check (rustup target add wasm32-unknown-unknown)")

    ndk = os.environ.get("ANDROID_NDK_HOME", "")
    tools = os.path.join(ndk, "toolchains", "llvm", "prebuilt",
                         "darwin-x86_64" if sys.platform == "darwin" else "linux-x86_64", "bin")
    if ndk and os.path.isdir(tools) and target_installed("aarch64-linux-android"):
        env = {
            "CC_aarch64_linux_android": os.path.join(tools, "aarch64-linux-android26-clang"),
            "CXX_aarch64_linux_android": os.path.join(tools, "aarch64-linux-android26-clang++"),
            "AR_aarch64_linux_android": os.path.join(tools, "llvm-ar"),
        }
        step("android check", ["cargo", "check", "-p", "zalor-android", "--target", "aarch64-linux-android",
                               "--locked"], env=dict(env, **deny_warnings))
    else:
        skipped.append("android check (set ANDROID_NDK_HOME and add the aarch64-linux-android target)")

    with open("Cargo.toml") as f:
        msrv = re.search(r'^rust-version\s*=\s*"([^"]+)"', f.read(), re.M).group(1)
    have = out("rustup", "toolchain", "list") if shutil.which("rustup") else ""
    if re.search(rf"^{re.escape(msrv)}[.-]", have, re.M):
        step("msrv", ["rustup", "run", msrv, "cargo", "check", "--workspace", "--all-targets", "--locked"],
             env={"CARGO_TARGET_DIR": os.path.join(meta["target_directory"], "msrv")})
    else:
        skipped.append(f"msrv (rustup toolchain install {msrv})")

    if shutil.which("cargo-deny"):
        step("cargo deny", ["cargo", "deny", "--all-features", "check"])
    else:
        skipped.append("cargo deny (cargo install --locked cargo-deny)")

    if shutil.which("node"):
        scripts = out("git", "ls-files", "tools/capture/*.js").split()
        step("node --check", ["sh", "-c", 'for f; do node --check "$f" || exit 1; done', "sh", *scripts])
        step("capture tests", ["sh", "-c", "node --test tools/capture/test/*.test.js"])
        if os.path.isdir("tools/capture/web/node_modules"):
            step("web capture tests", ["sh", "-c", "node --test test/*.test.js"], cwd="tools/capture/web")
        else:
            skipped.append("web capture tests (npm ci in tools/capture/web)")
    else:
        skipped.append("capture tool tests (node)")
    step("fixture converter tests",
         [sys.executable, "-m", "unittest", "discover", "-s", "tools/capture/to_fixtures", "-p", "test_*.py"])

    linters = [
        ("desktop-file-validate", "desktop-file-validate packaging/linux/*.desktop"),
        ("appstreamcli", "appstreamcli validate --no-net --explain packaging/linux/io.github.tnowad.Zalor.metainfo.xml"),
        ("xmllint", "xmllint --noout packaging/macos/Info.plist packaging/macos/entitlements.plist "
                    "packaging/icons/io.github.tnowad.Zalor.svg"),
        ("shellcheck", "shellcheck packaging/*/*.sh scripts/*.sh && "
                       "shellcheck --shell=bash --exclude=SC2034,SC2154,SC2164 packaging/arch/PKGBUILD"),
    ]
    for tool, command in linters:
        if shutil.which(tool):
            step(tool, ["sh", "-c", command])
        else:
            skipped.append(f"packaging: {tool}")

if full:
    skipped.append("run by CI only: the D-Bus tests, the icon and PKGBUILD version checks, "
                   "tests on macOS and Windows")
for what in skipped:
    print(f"skip {what}")
print(f"{'FAILED: ' + ', '.join(failed) if failed else 'all passed'} ({time.time() - started:.0f}s)")
sys.exit(1 if failed else 0)
PY
