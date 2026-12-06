# zalo-for-linux: post-login stall (no websocket), diagnosis

Date: 2026-12-06. Follows [capture-2026-12-06-qr-login.md](capture-2026-12-06-qr-login.md) §4.
Read-only investigation: nothing was launched, nothing in `~/Projects/zalo-for-linux` or
the capture profile was changed.

## TL;DR

`~/Projects/zalo-for-linux/app` is a **bare extraction of the macOS app.** None of
zalo-for-linux's patches is in it, and the Linux native modules (`sqlite3`,
`db-cross-v4`) are missing. The renderer's DB bootstrap (`waitForDBMigrate`, then
`Ge.start/Ge.wait`) needs SQLite, so it never finishes. The shared worker dies while
its modules load. `setEndpoints(zpw_ws)` / `setDecryptKey(zpw_enk)` never run. The
`case"LINUX":return 25;` in `main.js` is **one symptom** of the missing patches. It is
not the cause.

## 1. What the DB bootstrap waits on

Bundle `pc-dist/lazy/default-login-main-startup-shared-worker.459bb6df1994a71d701b.js`,
after `_checkNeedResetBeforeStartDb`:

```
await Be.waitForDBMigrate(Ue, features.db_migrate, features.full_disk_check).then(e => (… authenticate(Ue) …));
const Ge = ModuleContainer.resolve(Ta.a);
await Ge.start(features.migrate_db_sf), await Ge.wait();
```

`waitForDBMigrate` (defined in `pc-dist/lazy/main-startup.37664a5491452dc8e034.js`)
returns `new Promise(async i => …)`. It resolves `i(…)` only on the early "skip" or
"already migrated" branches, or later through `this.signalDone`. Branches that matter
here:

- `r = getIsMigrationStarted() || upgradeRequired()`.
- **First session on this machine** (`lDvZ.a(uid)`: uid not in localStorage's known-users
  list, which is always true on a fresh profile) and `!r`: logs
  `"[status] first session, silent migrate"` and calls
  `signalRestartAppToStartMigrate()`: `setAdaperTypeForDAL(SQLite)`, then
  `closeDB(() => $zFeatures.migrateDB.signalRestartAppToMigrate())`. It **returns without
  resolving**, because the app is supposed to relaunch. Main process
  (`main-dist/main.js`): IPC `migratedb:signal_restart` → `signalRestartToMigrate()` →
  `appQuitFlow.relaunch({args:[RESTART_APP_ARGS]})`.
- **Migration already started** (`r` true): "continue trickle", "start silent migrate" or
  "continue BigBang". All of them drive the SQLite side (`preload-sqlite` window /
  `utility-process-sqlite`) and resolve only when it reports back.

Native dependencies (`app/native/nativelibs/index.js`):

| accessor | requires | Linux result in this `app/` |
|---|---|---|
| `sqlite3()` | `sqlite3/binding/napi-v6-${platform}-${arch}/node_sqlite3.node` | only `napi-v6-darwin-{x64,arm64}` exist → **MODULE_NOT_FOUND** |
| `dbUtils()` (db-cross-v4) | `db-cross-v4/dist/binding.js`: darwin branch, otherwise `../prebuilt/window/electron_x86_64/…` | binding.js not patched (no `process.platform === 'linux'` branch), only darwin prebuilt → **MODULE_NOT_FOUND** |

Consumers: `sqlite3()` is used in `main.js`, `preload-render.js`, `preload-sqlite.js`,
`utility-process-sqlite.js` and others. `dbUtils()` is called **at module top level**
twice in `pc-dist/shared-worker.6ed8ac72dac5ca3df561.js`
(`const Ue=$znode.nativelibs.dbUtils()`, `const st=$znode.nativelibs.dbUtils()`). So the
shared worker's bundle throws while its modules load. That fits the capture: the
shared-worker page did nothing after the hooks were installed, in both runs.

Platform id: `getClientType()` (`iqBP` in main.js) feeds the UA
(`ZaloPC-linux-25v698`), the updater and window frame logic. Nothing found ties it to
the DB layer. The server accepted 25 for login. The patch comment itself names the tray
icon as "the only observed difference".

## 2. zalo-for-linux patches: applied?

All `app/` files are dated **Dec 1 16:40** (extract time). Only `preload-render.js`,
`preload-shared-worker.js`, `compact-app-preload.js` and `pc-dist/` (Dec 6 00:59) were
touched later, by zalor's capture patch.

| patch | marker checked | in `app/`? |
|---|---|---|
| patch-db-cross-v4 (main.js) | `case"LINUX":return 23;` | **no**: still `return 25` |
| patch-db-cross-v4 (binary) | `native/nativelibs/db-cross-v4/prebuilt/linux/electron/x64/db-cross-v4-native.node` | **no** |
| patch-db-cross-v4 (binding.js) | `process.platform === 'linux'` | **no** |
| patch-sqlite3 | `native/nativelibs/sqlite3/binding/napi-v6-linux-x64/node_sqlite3.node` | **no** (source `node_modules/sqlite3/build/Release/node_sqlite3.node` exists) |
| patch-linux-guards | `if("darwin"!==process.platform){this.isAppSigned=!1;return!1;}` | **no** |
| patch-offline-startup | `zalo-linux-offline*` in main-dist / pc-dist | **no** |
| patch-network-and-sync-fix | `isSupport(){return !0}` | **no** |
| patch-zcall-native | `ZCALL_ENGINE_JS` in main.js (`apply-patches.js` throws without it) | **no** |

So `apply-patches` never completed on this tree. It writes `main.js` before it
installs the db-cross binary, so it most likely never ran at all. The db-cross-v4 addon
was also **never built**: there is no `target/release/db-cross-v4-native.node` under the
repo root or `native/addons/db-cross-v4`. `patch-db-cross-v4` would throw "Missing
pre-built binary" anyway. Likely history: `npm run prepare-app` stopped at
STEP 2 `build-native` (which `process.exit(1)`s on any failed target), or only
`npm run extract` was run. `npm start` (`electron .` → root `main.js` →
`app/bootstrap.js`) still launches the unpatched app without complaint.

## 3. Profile evidence (`~/.local/share/zalor-capture-profile/ZaloData`)

- `cookie-migrate.log`, at both startups (18:00:03Z and 18:03:17Z):
  `[cookie-preserve] sqlite3 unavailable, skip: Cannot find module './binding/napi-v6-linux-x64/node_sqlite3.node'`
  with the require stack `…/app/native/nativelibs/sqlite3/sqlite3-binding.js` →
  `…/app/main-dist/main.js` → `…/zalo-for-linux/main.js`. **Direct proof that sqlite3
  does not load.**
- `database-config.json`: `sh_migrate_status = "2"` (enum `Qs9i`: 2 = `IN_PROGRESS`),
  `sh_adp-st = {"shared":1,"<uid>":1}` (DAL adapter switched),
  `sh_db4-ftu-required = true`. Run 1 (fresh profile) entered the migrate path. Run 2
  therefore takes the "migration started" branch, which waits on SQLite forever.
- `Database/_production/Migrate/` exists and is **empty**: no SQLite DB was ever created.
- `startup.log`: only two "start up" lines (01:00:03, 01:03:17 local). Run 1's events
  stop at 18:01:57Z, and run 2 starts 80 s later. That gap looks like a manual restart,
  not the automatic `restart app to migrate` relaunch (that would follow right away).
  `closeDB(cb)` probably never called back (the SQLite side is dead), so the relaunch
  signal was never sent. Not proven: the `cal/*.zlog` logs are binary/encoded.
- `cal/main.meta` currently parses
  (`{"current":38424,…,"startups":["6.12 01:03:17"]}`, matching the zlog size). The
  startup parse error was most likely a missing or empty meta on first run, unrelated to
  the DB.
- `cal/migrate-log.log`: ZaloPC path migration only ("Source directory does not exist.
  No migration needed."). Harmless.
- `Partitions/` is empty. `SingletonLock → archlinux-124300` is left over from run 2.

## 4. Ranked causes

1. **Unpatched `app/`: Linux sqlite3 / db-cross-v4 natives missing** (very high).
   Evidence: the logged MODULE_NOT_FOUND for sqlite3; no Linux binaries; binding.js has no
   Linux branch; `dbUtils()` is evaluated at load in the shared worker; migration stuck
   at `IN_PROGRESS` with an empty `Migrate/` directory; no marker from any patch.
   `waitForDBMigrate` cannot resolve without SQLite, so the block holding
   `setEndpoints(zpw_ws)` / `setDecryptKey` never runs.
2. **Fresh-profile first-session relaunch** (medium, only together with 1, or
   after 1 is fixed). On a new profile the client relaunches itself by design after the
   first login (`signalRestartToMigrate`). If that relaunch fails under `electron .` with
   zalo-for-linux's wrapper `main.js` (single-instance lock, `XDG_CONFIG_HOME` not passed
   on, tray `before-quit` handling), the first run stalls the same way. Checkable only
   once 1 is fixed.
3. **Capture patch / hooks** (low). No `capture.error`, every `hook.installed` is
   present, and cause 1 explains the shared worker's silence on its own. Can't be fully
   ruled out until a run without capture.
4. **Platform id 25 vs 23** (low). Nothing found that makes the DB layer depend on it.
   It is a marker that patches are missing, not a mechanism. The server accepts 25.

## 5. Discriminating tests (user runs these)

**A. Static, no launch** (confirms 1 in seconds):

```sh
cd ~/Projects/zalo-for-linux
ELECTRON_RUN_AS_NODE=1 ./node_modules/.bin/electron -e '
const n=require("./app/native/nativelibs");
for (const k of ["sqlite3","dbUtils"]) { try { n[k](); console.log(k,"OK"); } catch(e) { console.log(k,"FAIL",e.code,e.message.split("\n")[0]); } }'
```

Now: both `FAIL MODULE_NOT_FOUND`. After the fix: both `OK`.

**B. Rebuild, then run without capture on a throwaway profile:**

```sh
cd ~/Projects/zalo-for-linux
npm run build:native            # must end "All N native target(s) built successfully."
npm run prepare-app             # extract + build-native + apply-patches; must end "All platform patches applied successfully"
rg -c 'case"LINUX":return 23;|ZCALL_ENGINE_JS' app/main-dist/main.js
ls app/native/nativelibs/sqlite3/binding/napi-v6-linux-x64/ app/native/nativelibs/db-cross-v4/prebuilt/linux/electron/x64/
XDG_CONFIG_HOME="$(mktemp -d)" npm start
```

Log in with QR. Look for:

- `$XDG_CONFIG_HOME/ZaloData/cookie-migrate.log` has **no** "sqlite3 unavailable".
- `startup.log` gets a **second "start up" line within a few seconds of login** (the
  first-session relaunch). Then the conversation list loads and
  `Database/_production/…` contains SQLite files.
- If the patched app loads chats: cause 1 confirmed. If it still stalls and there is no
  second "start up" line right after login: cause 2 (relaunch broken under the wrapper).
  Quit, run `npm start` again with the same `XDG_CONFIG_HOME`, and if it then loads,
  cause 2 is confirmed.

**C. Capture again** (separates 3): re-apply the capture patch
(`node ~/Projects/zalor/tools/capture/patch-zalor-capture.js ~/Projects/zalo-for-linux/app`,
because `extract` wiped it) and run `tools/capture/zalor-capture-run` with a **new**
`--profile` directory. The old profile is stuck at `sh_migrate_status=2` with no DB; move
it aside rather than reuse it. Expect `ws.*` events within seconds of getLoginInfo. If B
works but C stalls, the hooks are at fault: bisect them as in the capture doc §4.

To isolate 4 (optional): after B works, change `return 23` back to `return 25` in
`app/main-dist/main.js` only and repeat B. The expected result is no change.

## 6. Proposed fix (not applied)

The fix for cause 1 is operational: run `npm run build:native` and
`npm run prepare-app` until both succeed, then re-apply the capture patch. To stop
this from happening silently again, fail fast when `app/` is unpatched.

`~/Projects/zalo-for-linux/main.js`:

```diff
@@ function bootstrap() {
   const bootstrapPath = path.join(appDir, 'bootstrap.js');
   if (!fs.existsSync(bootstrapPath)) {
     console.error('Zalo bootstrap.js not found at:', bootstrapPath);
     return;
   }
+  // An extracted-but-unpatched app starts, logs in, then hangs in the DB
+  // migration forever (no Linux sqlite3 / db-cross-v4). Refuse to start instead.
+  const libs = path.join(appDir, 'native', 'nativelibs');
+  const required = [
+    path.join(libs, 'sqlite3', 'binding', `napi-v6-linux-${process.arch}`, 'node_sqlite3.node'),
+    path.join(libs, 'db-cross-v4', 'prebuilt', 'linux', 'electron', process.arch, 'db-cross-v4-native.node'),
+  ];
+  const missing = required.filter((p) => !fs.existsSync(p));
+  if (missing.length) {
+    const msg = 'Zalo app is not patched for Linux (missing: ' + missing.join(', ') +
+      '). Run "npm run build:native && npm run prepare-app".';
+    console.error(msg);
+    dialog.showErrorBox('Zalo for Linux', msg);
+    app.exit(1);
+    return;
+  }
   process.chdir(appDir);
```

(`dialog` is already imported in that file. `showErrorBox` may be called before
`ready` on Linux.)

The same check fits in zalor's `tools/capture/zalor-capture-run`, next to the existing
`zalor-capture:begin` check, so a capture never starts on an unpatched tree:

```diff
+libs="$zfl/app/native/nativelibs"
+arch=$(uname -m); [ "$arch" = x86_64 ] && arch=x64; [ "$arch" = aarch64 ] && arch=arm64
+for f in "$libs/sqlite3/binding/napi-v6-linux-$arch/node_sqlite3.node" \
+         "$libs/db-cross-v4/prebuilt/linux/electron/$arch/db-cross-v4-native.node"; do
+  [ -f "$f" ] || { echo "error: $f missing: zalo-for-linux app/ is not patched (npm run build:native && npm run prepare-app)" >&2; exit 1; }
+done
```
