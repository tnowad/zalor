'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawnSync } = require('child_process');
const patch = require('../patch-zalor-capture');

const REAL_APP = process.env.ZALO_APP_DIR || path.join(os.homedir(), 'Projects', 'zalo-for-linux', 'app');

function fakeApp() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-patch-'));
  fs.mkdirSync(path.join(dir, 'pc-dist'));
  fs.mkdirSync(path.join(dir, 'main-dist'));
  for (const f of ['login.html', 'index.html', 'child.html', 'shared-worker.html']) {
    fs.writeFileSync(path.join(dir, 'pc-dist', f), `<!doctype html><html><head><title>${f}</title></head><body><script>window.__ZaBUNDLENAME__='${f}'</script><script src="x.js"></script></body></html>`);
  }
  fs.writeFileSync(path.join(dir, 'pc-dist', 'trust-worker.abc123.js'), '__ZaBUNDLENAME__="trust-worker";self.x=1;\n');
  fs.writeFileSync(path.join(dir, 'main-dist', 'preload-render.js'), '"use strict";var a=1;\n//# sourceMappingURL=x.map\n');
  fs.writeFileSync(path.join(dir, 'main-dist', 'preload-shared-worker.js'), 'var b=2;\n');
  return dir;
}

function snapshot(dir) {
  const out = {};
  for (const sub of ['pc-dist', 'main-dist']) {
    for (const f of fs.readdirSync(path.join(dir, sub))) out[`${sub}/${f}`] = fs.readFileSync(path.join(dir, sub, f), 'utf8');
  }
  return out;
}

const quiet = (fn) => {
  const log = console.log;
  const warn = console.warn;
  console.log = () => {};
  console.warn = () => {};
  try { return fn(); } finally { console.log = log; console.warn = warn; }
};

test('apply inserts the hook first in every page, appends sinks, prepends the worker prelude', () => {
  const dir = fakeApp();
  quiet(() => patch.apply(dir));
  const s = snapshot(dir);
  assert.ok(s['pc-dist/zalor-capture.js'].includes('__zalorCaptureSink'));
  for (const f of ['login.html', 'index.html', 'child.html', 'shared-worker.html']) {
    const html = s[`pc-dist/${f}`];
    assert.ok(html.indexOf('src="zalor-capture.js"') < html.indexOf('<script>window.__ZaBUNDLENAME__'), f);
  }
  assert.ok(s['main-dist/preload-render.js'].startsWith('"use strict";var a=1;'));
  assert.ok(s['main-dist/preload-render.js'].includes('zalor-capture:begin'));
  assert.ok(s['main-dist/preload-shared-worker.js'].includes('zalor-capture:end'));
  assert.ok(s['pc-dist/trust-worker.abc123.js'].startsWith('/* zalor-capture:begin */'));
  for (const f of ['main-dist/preload-render.js', 'main-dist/preload-shared-worker.js', 'pc-dist/trust-worker.abc123.js', 'pc-dist/zalor-capture.js']) {
    const r = spawnSync(process.execPath, ['--check', path.join(dir, f)], { encoding: 'utf8' });
    assert.equal(r.status, 0, f + ': ' + r.stderr);
  }
});

test('apply is idempotent and revert restores the original bytes', () => {
  const dir = fakeApp();
  const before = snapshot(dir);
  quiet(() => patch.apply(dir));
  const once = snapshot(dir);
  quiet(() => patch.apply(dir));
  assert.deepEqual(snapshot(dir), once);
  quiet(() => patch.revert(dir));
  assert.deepEqual(snapshot(dir), before);
});

test('apply refuses a directory that is not an extracted app', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-patch-empty-'));
  assert.throws(() => patch.apply(dir), /Not an extracted Zalo app dir/);
});

test('the patched preload exposes the sink only when enabled', () => {
  const dir = fakeApp();
  quiet(() => patch.apply(dir));
  const code = fs.readFileSync(path.join(dir, 'main-dist', 'preload-render.js'), 'utf8');
  const capDir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-patch-cap-'));
  function run(env) {
    const exposed = {};
    const electron = { contextBridge: { exposeInMainWorld: (k, v) => { exposed[k] = v; } } };
    const req = (n) => (n === 'electron' ? electron : require(n));
    const win = { location: { href: 'file:///app/pc-dist/index.html' }, addEventListener() {} };
    const proc = { env, pid: 77, ppid: 1, versions: {} };
    // eslint-disable-next-line no-new-func
    new Function('require', 'window', 'process', code)(req, win, proc);
    return exposed;
  }
  assert.deepEqual(run({ ZALOR_CAPTURE_DIR: capDir }), {});
  const exposed = run({ ZALOR_CAPTURE_DIR: capDir, ZALOR_CAPTURE: '1', ZALOR_CAPTURE_SESSION: 'p' });
  assert.equal(exposed.__zalorCaptureSink.enabled, true);
  exposed.__zalorCaptureSink.write(JSON.stringify({ v: 1, kind: 'k', plain: { zpw_sek: 'SECRET-SEK' } }));
  const text = fs.readFileSync(path.join(capDir, 'p', 'index-77.jsonl'), 'utf8');
  assert.ok(!text.includes('SECRET-SEK'));
});

test('real Zalo bundles still parse after patching (copies, skipped without the app)', { skip: !fs.existsSync(path.join(REAL_APP, 'main-dist', 'preload-render.js')) }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-patch-real-'));
  fs.mkdirSync(path.join(dir, 'pc-dist'));
  fs.mkdirSync(path.join(dir, 'main-dist'));
  const pcFiles = fs.readdirSync(path.join(REAL_APP, 'pc-dist')).filter((f) => /\.html$/.test(f) || /^trust-worker\..*\.js$/.test(f));
  for (const f of pcFiles) fs.copyFileSync(path.join(REAL_APP, 'pc-dist', f), path.join(dir, 'pc-dist', f));
  for (const f of ['preload-render.js', 'preload-shared-worker.js', 'compact-app-preload.js']) {
    if (fs.existsSync(path.join(REAL_APP, 'main-dist', f))) fs.copyFileSync(path.join(REAL_APP, 'main-dist', f), path.join(dir, 'main-dist', f));
  }
  if (fs.readFileSync(path.join(dir, 'main-dist', 'preload-render.js'), 'utf8').includes('zalor-capture:begin')) quiet(() => patch.revert(dir));
  const before = snapshot(dir);
  quiet(() => patch.apply(dir));
  const files = fs.readdirSync(path.join(dir, 'main-dist')).map((f) => path.join(dir, 'main-dist', f))
    .concat(fs.readdirSync(path.join(dir, 'pc-dist')).filter((f) => f.endsWith('.js')).map((f) => path.join(dir, 'pc-dist', f)));
  for (const f of files) {
    const r = spawnSync(process.execPath, ['--check', f], { encoding: 'utf8' });
    assert.equal(r.status, 0, path.basename(f) + ': ' + r.stderr);
  }
  for (const f of ['login.html', 'index.html', 'shared-worker.html']) {
    assert.ok(fs.readFileSync(path.join(dir, 'pc-dist', f), 'utf8').includes('<script src="zalor-capture.js">'), f);
  }
  quiet(() => patch.revert(dir));
  assert.deepEqual(snapshot(dir), before);
});

test('--status reports installed, absent and outdated, with a failing exit code unless current', () => {
  const dir = fakeApp();
  const run = () => spawnSync(process.execPath, [path.join(__dirname, '..', 'patch-zalor-capture.js'), '--status', dir], { encoding: 'utf8' });
  let r = run();
  assert.equal(r.status, 1);
  assert.match(r.stdout, /absent +main-dist\/preload-render\.js/);
  quiet(() => patch.apply(dir));
  r = run();
  assert.equal(r.status, 0, r.stdout + r.stderr);
  fs.appendFileSync(path.join(dir, 'pc-dist', 'zalor-capture.js'), '\n// stale\n');
  r = run();
  assert.equal(r.status, 1);
  assert.match(r.stdout, /outdated +pc-dist\/zalor-capture\.js/);
  const rows = quiet(() => patch.status(dir, { setExitCode: false }));
  assert.equal(rows.ok, false);
  fs.rmSync(dir, { recursive: true, force: true });
});

test('zalor-capture-run refuses an app without Linux natives, then an unpatched or outdated one', () => {
  const zfl = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-zfl-'));
  const app = path.join(zfl, 'app');
  fs.cpSync(fakeApp(), app, { recursive: true });
  const env = Object.assign({}, process.env, { ZALOR_CAPTURE_DIR: path.join(zfl, 'out'), XDG_DATA_HOME: path.join(zfl, 'data') });
  const run = () => spawnSync('bash', [path.join(__dirname, '..', 'zalor-capture-run'), '--zfl', zfl, '--session', 't'], { encoding: 'utf8', env });
  let r = run();
  assert.equal(r.status, 1);
  assert.match(r.stderr, /node_sqlite3\.node/);
  assert.match(r.stderr, /db-cross-v4-native\.node/);
  assert.match(r.stderr, /not patched for Linux/);
  const arch = { x64: 'x64', arm64: 'arm64', arm: 'arm' }[process.arch] || process.arch;
  const natives = [
    path.join(app, 'native', 'nativelibs', 'sqlite3', 'binding', `napi-v6-linux-${arch}`, 'node_sqlite3.node'),
    path.join(app, 'native', 'nativelibs', 'db-cross-v4', 'prebuilt', 'linux', 'electron', arch, 'db-cross-v4-native.node')
  ];
  for (const f of natives) { fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, ''); }
  r = run();
  assert.equal(r.status, 1);
  assert.match(r.stderr, /capture patch not installed or outdated/);
  quiet(() => patch.apply(app));
  fs.appendFileSync(path.join(app, 'main-dist', 'preload-render.js'), '');
  fs.writeFileSync(path.join(app, 'pc-dist', 'zalor-capture.js'), '// old hooks\n');
  r = run();
  assert.equal(r.status, 1);
  assert.match(r.stderr, /outdated/);
  assert.ok(!fs.existsSync(path.join(zfl, 'out', 't')), 'no session was started');
  fs.rmSync(zfl, { recursive: true, force: true });
});
