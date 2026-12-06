'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const redact = require('../lib/redact');
const sinkLib = require('../lib/sink-preload');

function tmp() { return fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-sink-')); }
function cfg(env, extra = {}) {
  return sinkLib.resolveConfig(Object.assign({ env, fs, os, path, ppid: 4242, now: new Date(2026, 11, 6) }, extra));
}

test('disabled by default', () => {
  const dir = tmp();
  assert.deepEqual(cfg({ ZALOR_CAPTURE_DIR: dir }), { enabled: false });
  assert.deepEqual(cfg({ ZALOR_CAPTURE_DIR: dir, ZALOR_CAPTURE: '0' }), { enabled: false });
});

test('env var enables redact mode, raw needs an explicit opt-in', () => {
  const dir = tmp();
  const a = cfg({ ZALOR_CAPTURE_DIR: dir, ZALOR_CAPTURE: '1', ZALOR_CAPTURE_SESSION: 's1' });
  assert.equal(a.enabled, true);
  assert.equal(a.mode, 'redact');
  assert.equal(a.sessionDir, path.join(dir, 's1'));
  assert.equal(cfg({ ZALOR_CAPTURE_DIR: dir, ZALOR_CAPTURE: '1', ZALOR_CAPTURE_RAW: '1' }).mode, 'raw');
  assert.equal(cfg({ ZALOR_CAPTURE_DIR: dir, ZALOR_CAPTURE: 'raw' }).mode, 'raw');
});

test('flag file enables capture; content "raw" selects raw mode', () => {
  const dir = tmp();
  fs.writeFileSync(path.join(dir, 'enable'), '');
  const a = cfg({ ZALOR_CAPTURE_DIR: dir });
  assert.equal(a.enabled, true);
  assert.equal(a.mode, 'redact');
  assert.equal(a.session, 'auto-20261206-p4242');
  fs.writeFileSync(path.join(dir, 'enable'), 'raw\n');
  assert.equal(cfg({ ZALOR_CAPTURE_DIR: dir }).mode, 'raw');
});

test('default base dir follows XDG_DATA_HOME, then ~/.local/share', () => {
  assert.equal(sinkLib.baseDirFrom({ XDG_DATA_HOME: '/x/data' }, os, path), '/x/data/zalor-capture');
  assert.equal(sinkLib.baseDirFrom({}, os, path), path.join(os.homedir(), '.local', 'share', 'zalor-capture'));
});

test('session names are sanitized', () => {
  assert.equal(sinkLib.sanitizeName('../../etc/passwd'), 'etc-passwd');
  const dir = tmp();
  assert.equal(cfg({ ZALOR_CAPTURE_DIR: dir, ZALOR_CAPTURE: '1', ZALOR_CAPTURE_SESSION: '../evil' }).sessionDir, path.join(dir, 'evil'));
});

test('sinks of one session share the salt; files are 0600 and dirs 0700', () => {
  const dir = tmp();
  const config = cfg({ ZALOR_CAPTURE_DIR: path.join(dir, 'base'), ZALOR_CAPTURE: '1', ZALOR_CAPTURE_SESSION: 'shared' });
  const deps = { fs, path, crypto, redact };
  const a = sinkLib.createSink({ config, page: 'login', pid: 1, deps });
  const b = sinkLib.createSink({ config, page: 'shared-worker', pid: 2, deps });
  a.write(JSON.stringify({ v: 1, kind: 'k', plain: { uid: '123456789' } }));
  b.write(JSON.stringify({ v: 1, kind: 'k', plain: { uid: '123456789' } }) + '\n' + 'not json');
  a.close(); b.close();
  const la = fs.readFileSync(a.file, 'utf8').trim().split('\n').map((l) => JSON.parse(l));
  const lb = fs.readFileSync(b.file, 'utf8').trim().split('\n').map((l) => JSON.parse(l));
  assert.equal(la[0].plain.uid, lb[0].plain.uid);
  assert.match(la[0].plain.uid, /^<redacted:id:/);
  assert.equal(lb[1].kind, 'capture.error');
  assert.equal(la[0].pid, 1);
  assert.equal(lb[0].pid, 2);
  const mode = (f) => fs.statSync(f).mode & 0o777;
  assert.equal(mode(a.file), 0o600);
  assert.equal(mode(path.join(config.sessionDir, 'salt')), 0o600);
  assert.equal(mode(path.join(config.sessionDir, 'meta.json')), 0o600);
  assert.equal(mode(config.sessionDir), 0o700);
  assert.equal(mode(config.baseDir), 0o700);
  assert.equal(JSON.parse(fs.readFileSync(path.join(config.sessionDir, 'meta.json'), 'utf8')).mode, 'redact');
  assert.equal(fs.readdirSync(config.sessionDir).filter((f) => f.startsWith('.salt')).length, 0);
});

test('raw mode writes events unchanged and creates no salt', () => {
  const dir = tmp();
  const config = cfg({ ZALOR_CAPTURE_DIR: dir, ZALOR_CAPTURE: 'raw', ZALOR_CAPTURE_SESSION: 'r' });
  const s = sinkLib.createSink({ config, page: 'index', pid: 3, deps: { fs, path, crypto, redact } });
  s.write(JSON.stringify({ v: 1, kind: 'k', plain: { zpw_enk: 'KEY' } }));
  s.close();
  assert.equal(JSON.parse(fs.readFileSync(s.file, 'utf8')).plain.zpw_enk, 'KEY');
  assert.equal(fs.existsSync(path.join(config.sessionDir, 'salt')), false);
});

test('install() exposes nothing when disabled and a sink when enabled', () => {
  const dir = tmp();
  const exposed = {};
  const fakeElectron = { contextBridge: { exposeInMainWorld: (k, v) => { exposed[k] = v; } } };
  const req = (n) => (n === 'electron' ? fakeElectron : n === './redact' ? redact : require(n));
  const win = { location: { href: 'file:///opt/app/pc-dist/login.html?x=1' }, addEventListener() {} };
  assert.equal(sinkLib.install({ require: req, window: win, process: { env: { ZALOR_CAPTURE_DIR: dir }, pid: 5, ppid: 6 } }), null);
  assert.deepEqual(exposed, {});
  const env = { ZALOR_CAPTURE_DIR: dir, ZALOR_CAPTURE: '1', ZALOR_CAPTURE_SESSION: 'inst' };
  const api = sinkLib.install({ require: req, window: win, process: { env, pid: 5, ppid: 6, versions: {} } });
  assert.equal(exposed.__zalorCaptureSink, api);
  assert.equal(api.mode, 'redact');
  api.write(JSON.stringify({ v: 1, kind: 'x' }));
  const lines = fs.readFileSync(path.join(dir, 'inst', 'login-5.jsonl'), 'utf8').trim().split('\n').map((l) => JSON.parse(l));
  assert.equal(lines[0].kind, 'capture.start');
  assert.equal(lines[1].kind, 'x');
});

test('install() swallows its own failures', () => {
  const req = () => { throw new Error('boom'); };
  assert.equal(sinkLib.install({ require: req, window: {}, process: { env: { ZALOR_CAPTURE: '1' } } }), null);
});

test('binary bodies: raw mode stores a 0600 .bin under bodies/ and references it', () => {
  const dir = tmp();
  const config = cfg({ ZALOR_CAPTURE_DIR: dir, ZALOR_CAPTURE: 'raw', ZALOR_CAPTURE_SESSION: 'bin' });
  const s = sinkLib.createSink({ config, page: 'shared-worker', pid: 7, deps: { fs, path, crypto, redact } });
  const body = Buffer.from([0, 1, 2, 3, 0xfe]);
  s.write(JSON.stringify({ v: 1, kind: 'http.response', id: 'f1', duration_ms: 3, body_ms: 2, len: 5, body_bin: { $b64: body.toString('base64'), len: 5 } }));
  s.close();
  const ev = JSON.parse(fs.readFileSync(s.file, 'utf8'));
  assert.equal(ev.body_bin.$b64, undefined);
  assert.equal(ev.body_bin.file, 'bodies/shared-worker-7-1.bin');
  assert.equal(ev.body_bin.sha256, crypto.createHash('sha256').update(body).digest('hex'));
  const file = path.join(config.sessionDir, ev.body_bin.file);
  assert.deepEqual(fs.readFileSync(file), body);
  assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  assert.equal(fs.statSync(path.dirname(file)).mode & 0o777, 0o700);
});

test('binary bodies: redact mode keeps size, hash and timing, and writes no file', () => {
  const dir = tmp();
  const config = cfg({ ZALOR_CAPTURE_DIR: dir, ZALOR_CAPTURE: '1', ZALOR_CAPTURE_SESSION: 'binr' });
  const s = sinkLib.createSink({ config, page: 'shared-worker', pid: 7, deps: { fs, path, crypto, redact } });
  s.write(JSON.stringify({ v: 1, kind: 'http.response', id: 'f1', duration_ms: 3, body_ms: 2, len: 4, body_bin: { $b64: 'AAECAw==', len: 4 } }));
  s.close();
  const ev = JSON.parse(fs.readFileSync(s.file, 'utf8'));
  assert.deepEqual(Object.keys(ev.body_bin).sort(), ['$redacted', 'hmac', 'len']);
  assert.deepEqual([ev.duration_ms, ev.body_ms, ev.len], [3, 2, 4]);
  assert.equal(fs.existsSync(path.join(config.sessionDir, 'bodies')), false);
});
