#!/usr/bin/env bash
# Checks what you changed, or everything CI checks. Prints failures only; full logs are kept in
# target/check-logs/. See CONTRIBUTING.md, "Check before you push".
#
#   scripts/check.sh              fmt, clippy and tests for the changed crates and their dependents
#   scripts/check.sh --full       everything CI runs that this machine has the tools for
#   scripts/check.sh --base REF   compare with REF instead of origin/main (or CHECK_BASE=REF)
#   scripts/check.sh --changed    the above, and the other checks of CI that the change can affect
#                                 (wasm, Android, features, rustdoc, tools, packaging, cargo-deny)
#   scripts/check.sh --list       only say which crates would be checked
#   scripts/check.sh --plan       say which CI jobs the change can affect, as name=true|false
#
# What needs no cargo build (fmt, cargo-deny, linters, tool tests) runs beside the cargo steps,
# and test binaries run several at a time, the slowest of the last run first. CHECK_JOBS (default
# 4) sets how many. The Rust version of CI is used when it is installed.
command -v python3 >/dev/null || { echo "check.sh needs python3" >&2; exit 2; }
exec python3 -I - "$(cd "$(dirname "$0")/.." && pwd)" "$@" <<'PY'
import json, os, re, shutil, subprocess, sys, threading, time
from concurrent.futures import ThreadPoolExecutor, as_completed

root, args = sys.argv[1], sys.argv[2:]
full = changed_mode = listing = planning = False
base = os.environ.get("CHECK_BASE", "origin/main")
while args:
    a = args.pop(0)
    if a == "--full":
        full = True
    elif a == "--changed":
        changed_mode = True
    elif a == "--list":
        listing = True
    elif a == "--plan":
        planning = True
    elif a == "--base" and args:
        base = args.pop(0)
    else:
        sys.exit("usage: scripts/check.sh [--changed|--full] [--base REF] [--list|--plan]")
os.chdir(root)
started = time.time()


def out(*cmd):
    return subprocess.run(cmd, check=True, stdout=subprocess.PIPE, text=True).stdout


def use_ci_toolchain():
    """The version CI checks with (.github/actions/rust): an older one misses lints."""
    if "RUSTUP_TOOLCHAIN" in os.environ or not shutil.which("rustup"):
        return
    with open(".github/actions/rust/action.yml") as f:
        pinned = re.search(r'^\s*toolchain:\s*"([^"]+)"', f.read(), re.M)
    if pinned and re.search(rf"^{re.escape(pinned.group(1))}-", out("rustup", "toolchain", "list"), re.M):
        os.environ["RUSTUP_TOOLCHAIN"] = pinned.group(1)


use_ci_toolchain()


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
    ("apps/zalor-android/android/", "zalor-android"),
    ("packaging/icons/", "zalor-ui"),
    ("packaging/linux/", "zalor-desktop"),
    ("docs/guide/", "zalor-ui"),
]
# Guard tests of these crates read every source file under crates/ and apps/.
SCANNERS = ["zalor-ui", "zalor-backend", "zalo-redact"]
# A change to one of these can change what any crate compiles to or what is said about it.
EVERY_CRATE = ("Cargo.toml", "Cargo.lock", ".cargo/", "rust-toolchain", "clippy.toml",
               ".github/actions/rust/")


def changed_paths():
    """Paths changed against the base, or None when there is nothing to compare with."""
    merge_base = subprocess.run(["git", "merge-base", base, "HEAD"], stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, text=True)
    if merge_base.returncode:
        print(f"cannot compare with {base}: checking everything", file=sys.stderr)
        return None
    changed = out("git", "diff", "--name-only", "--no-renames", merge_base.stdout.strip()).split("\n")
    changed += out("git", "ls-files", "--others", "--exclude-standard").split("\n")
    return [p for p in changed if p]


def affected(changed):
    """The crates to check, or None for all of them."""
    if changed is None:
        return None
    hit, also = set(), set()
    for path in changed:
        if path.startswith(EVERY_CRATE):
            return None
        hit.update(name for name, d in dirs.items() if path.startswith(d + "/"))
        also.update(name for prefix, name in READS if path.startswith(prefix))
        if path.startswith(("crates/", "apps/")) and path.endswith((".rs", ".java")):
            also.update(SCANNERS)
    # And every crate that depends on a changed one, directly or not.
    while True:
        more = {name for name, p in packages.items()
                if name not in hit and any(d["name"] in hit for d in p["dependencies"])}
        if not more:
            return sorted(hit | (also & set(packages)))
        hit |= more


def mac_code(path):
    """Whether a changed file holds code that only macOS builds, or that differs there."""
    if path.startswith("packaging/macos/"):
        return True
    if not path.endswith(".rs") or not os.path.isfile(path):
        return False
    with open(path, errors="replace") as f:
        return bool(re.search(r'"macos"|"apple"|(cfg|not|any|all)!?\(unix|mac_cmd|Modifiers::COMMAND',
                              f.read()))


def plan(changed, crates):
    """Which kinds of check the change can affect."""
    # CI's own files could alter any job, so all of them run.
    every = changed is None or any(p.startswith((".github/", "scripts/check.sh")) for p in changed)

    def touched(*prefixes):
        return every or any(p.startswith(prefixes) for p in changed)

    def has(*names):
        return every or crates is None or any(n in crates for n in names)

    return {
        "rust": every or crates is None or bool(crates),
        "wasm": has("zalor-web"),
        "android": has("zalor-android"),
        "features": has("zalo-client", "zalo-realtime"),
        "tools": touched("tools/"),
        "packaging": touched("packaging/", "scripts/", "Cargo.toml"),
        "deny": touched("Cargo.lock", "deny.toml") or any(
            p.endswith("Cargo.toml") for p in changed),
        "macos": every or any(p in ("Cargo.toml", "Cargo.lock") or mac_code(p) for p in changed),
    }


failed, skipped = [], []
printing = threading.Lock()


def step(name, cmd, env=None, cwd=None):
    """Runs one command quietly; on failure shows the end of its log."""
    log = os.path.join(logs, re.sub(r"[^\w.-]+", "-", name) + ".log")
    t = time.time()
    with open(log, "w") as f:
        code = subprocess.run(cmd, stdout=f, stderr=subprocess.STDOUT, cwd=cwd,
                              env=dict(os.environ, **(env or {}))).returncode
    with printing:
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
    # How long each took last time: the slow ones start first, so that none is left running alone
    # at the end. One not seen before starts before all of those, the biggest first.
    times_file = os.path.join(logs, "test-times.json")
    try:
        with open(times_file) as f:
            times = json.load(f)
    except (OSError, ValueError):
        times = {}

    def run(item):
        _, label, exe, crate = item
        log = os.path.join(logs, label.replace(" ", "-") + ".log")
        t = time.time()
        with open(log, "w") as f:
            code = subprocess.run([exe, "--quiet"], cwd=crate, stdout=f, stderr=subprocess.STDOUT,
                                  env=dict(os.environ, CARGO_MANIFEST_DIR=crate)).returncode
        times[label] = round(time.time() - t, 2)
        return label, log, code

    t, bad = time.time(), 0
    jobs = int(os.environ.get("CHECK_JOBS", "4"))
    order = sorted(bins, key=lambda b: (times.get(b[1], float("inf")), b[0]), reverse=True)
    with ThreadPoolExecutor(max(1, jobs)) as pool:
        for done in as_completed([pool.submit(run, b) for b in order]):
            label, log, code = done.result()
            if code:
                bad += 1
                failed.append(label)
                print(f"FAIL {label} (exit {code})")
                show(log)
    with open(times_file, "w") as f:
        json.dump(times, f)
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


changed = None if full else changed_paths()
crates = affected(changed)
needs = plan(changed, crates)
if planning:
    for name, yes in needs.items():
        print(f"{name}={'true' if yes else 'false'}")
    sys.exit(0)
if listing:
    print("every crate" if crates is None else " ".join(crates) or "no crate")
    sys.exit(0)

# Beside the cargo builds, which hold the build lock one at a time: what needs no build.
side = ThreadPoolExecutor(4)
beside = []


def aside(*args, **kwargs):
    beside.append(side.submit(step, *args, **kwargs))


def wanted(kind):
    return full or (changed_mode and needs[kind])


aside("fmt", ["cargo", "fmt", "--all", "--check"])
aside("changelog", [sys.executable, "-I", ".github/scripts/changelog-guard.py"])

if wanted("deny"):
    if shutil.which("cargo-deny"):
        aside("cargo deny", ["cargo", "deny", "--all-features", "check"])
    else:
        skipped.append("cargo deny (cargo install --locked cargo-deny)")

if wanted("tools"):
    if shutil.which("node"):
        scripts = out("git", "ls-files", "tools/capture/*.js").split()
        aside("node --check", ["sh", "-c", 'for f; do node --check "$f" || exit 1; done', "sh", *scripts])
        aside("capture tests", ["sh", "-c", "node --test tools/capture/test/*.test.js"])
        if os.path.isdir("tools/capture/web/node_modules"):
            aside("web capture tests", ["sh", "-c", "node --test test/*.test.js"], cwd="tools/capture/web")
        else:
            skipped.append("web capture tests (npm ci in tools/capture/web)")
    else:
        skipped.append("capture tool tests (node)")
    aside("fixture converter tests",
          [sys.executable, "-m", "unittest", "discover", "-s", "tools/capture/to_fixtures", "-p", "test_*.py"])

if wanted("packaging"):
    linters = [
        ("desktop-file-validate", "desktop-file-validate packaging/linux/*.desktop"),
        ("appstreamcli", "appstreamcli validate --no-net --explain packaging/linux/io.github.tnowad.Zalor.metainfo.xml"),
        ("xmllint", "xmllint --noout packaging/macos/Info.plist packaging/macos/entitlements.plist "
                    "packaging/icons/io.github.tnowad.Zalor.svg"),
        ("shellcheck", "shellcheck packaging/*.sh packaging/*/*.sh .github/scripts/*.sh scripts/*.sh && "
                       "shellcheck --shell=bash --exclude=SC2034,SC2154,SC2164 packaging/arch/PKGBUILD"),
    ]
    for tool, command in linters:
        if shutil.which(tool):
            aside(tool, ["sh", "-c", command])
        else:
            skipped.append(f"packaging: {tool}")

if crates == []:
    print(f"no crate changed against {base} (--full checks everything)")
else:
    selection = ["--workspace"] if crates is None else [a for c in crates for a in ("-p", c)]
    print("checking " + ("every crate" if crates is None else " ".join(crates)), flush=True)
    clippy("clippy", selection)
    # The cross checks come before the tests, so a fault that only they see shows early. CI runs
    # both with warnings denied: code built only there is seen nowhere else.
    deny_warnings = {"RUSTFLAGS": "-D warnings"}
    if wanted("wasm"):
        if target_installed("wasm32-unknown-unknown"):
            step("wasm check", ["cargo", "check", "-p", "zalor-web", "--target", "wasm32-unknown-unknown",
                                "--locked"], env=deny_warnings)
        else:
            skipped.append("wasm check (rustup target add wasm32-unknown-unknown)")
    if wanted("android"):
        ndk = os.environ.get("ANDROID_NDK_HOME", "")
        tools = os.path.join(ndk, "toolchains", "llvm", "prebuilt",
                             "darwin-x86_64" if sys.platform == "darwin" else "linux-x86_64", "bin")
        if ndk and os.path.isdir(tools) and target_installed("aarch64-linux-android"):
            env = {
                "CC_aarch64_linux_android": os.path.join(tools, "aarch64-linux-android26-clang"),
                "CXX_aarch64_linux_android": os.path.join(tools, "aarch64-linux-android26-clang++"),
                "AR_aarch64_linux_android": os.path.join(tools, "llvm-ar"),
            }
            step("android check", ["cargo", "clippy", "-p", "zalor-android", "--target", "aarch64-linux-android",
                                   "--locked", "--message-format=short", "--", "-D", "warnings"],
                 env=dict(env, **deny_warnings))
        else:
            skipped.append("android check (set ANDROID_NDK_HOME and add the aarch64-linux-android target)")
        jvm = "apps/zalor-android/jvm-tests/run.sh"
        if os.path.isfile(jvm) and (shutil.which("javac") or os.environ.get("JAVA_HOME")):
            aside("android jvm tests", ["bash", jvm])
        elif os.path.isfile(jvm):
            skipped.append("android jvm tests (set JAVA_HOME)")
        skipped.append("Java compile and lint (gradle :app:compileDebugJavaWithJavac :app:lintDebug "
                       "in apps/zalor-android/android)")

    tests(selection)
    libs = [n for n in (crates or packages) if any("lib" in t["kind"] for t in packages[n]["targets"])
            and has_doctests(n)]
    if libs:
        step("doc tests", ["cargo", "test", "--doc", "--locked", *[a for c in libs for a in ("-p", c)]])

    if wanted("features"):
        lib_features = [
            ("clippy zalo-client unverified-api", ["-p", "zalo-client", "--features", "unverified-api"]),
            ("clippy zalo-client no features", ["-p", "zalo-client", "--no-default-features"]),
            ("clippy testing features", ["-p", "zalo-client", "-p", "zalo-realtime", "--features", "testing"]),
        ]
        for name, extra in lib_features:
            clippy(name, extra)
    if full or changed_mode:
        step("rustdoc", ["cargo", "doc", "--no-deps", "--locked", *selection],
             env={"RUSTDOCFLAGS": "-D warnings"})

if full:
    # --workspace --all-targets as the tests above: `-p zalor-ui` would build everything again.
    step("perf tests", ["cargo", "test", "--workspace", "--all-targets", "--locked", "perf_", "--",
                        "--ignored"])

    with open("Cargo.toml") as f:
        msrv = re.search(r'^rust-version\s*=\s*"([^"]+)"', f.read(), re.M).group(1)
    have = out("rustup", "toolchain", "list") if shutil.which("rustup") else ""
    if re.search(rf"^{re.escape(msrv)}[.-]", have, re.M):
        step("msrv", ["rustup", "run", msrv, "cargo", "check", "--workspace", "--all-targets", "--locked"],
             env={"CARGO_TARGET_DIR": os.path.join(meta["target_directory"], "msrv")})
    else:
        skipped.append(f"msrv (rustup toolchain install {msrv})")

for done in beside:
    done.result()

if full or changed_mode:
    skipped.append("run by CI only: the D-Bus tests, the icon and PKGBUILD version checks, "
                   f"tests on macOS and Windows{'' if full else ', msrv and the perf_ tests'}")
for what in skipped:
    print(f"skip {what}")
print(f"{'FAILED: ' + ', '.join(failed) if failed else 'all passed'} ({time.time() - started:.0f}s)")
sys.exit(1 if failed else 0)
PY
