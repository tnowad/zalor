'use strict';

// Capture sink for the Electron preload scripts (preload-render.js,
// preload-shared-worker.js, compact-app-preload.js).
//
// patch-zalor-capture.js appends this file (with redact.js) to each preload.
// When capture is enabled it exposes `window.__zalorCaptureSink` to the page's
// main world. The page hooks (hooks/zalor-capture.js) send batches of JSON
// lines to `write()`; this side redacts them and appends them to a 0600 file.
// When capture is not enabled nothing is exposed and the page hooks stay inert.
//
// Enable with one of:
//   ZALOR_CAPTURE=1            (redact mode)
//   ZALOR_CAPTURE=raw or ZALOR_CAPTURE_RAW=1   (raw mode, secrets included)
//   a file named `enable` in the capture base dir; its content `raw` selects raw mode
//
// Nothing here opens a network connection.

const CAPTURE_VERSION = 1;
const SINK_GLOBAL = '__zalorCaptureSink';

function baseDirFrom(env, os, path) {
  if (env.ZALOR_CAPTURE_DIR) return path.resolve(env.ZALOR_CAPTURE_DIR);
  const dataHome = env.XDG_DATA_HOME && path.isAbsolute(env.XDG_DATA_HOME)
    ? env.XDG_DATA_HOME
    : path.join(os.homedir(), '.local', 'share');
  return path.join(dataHome, 'zalor-capture');
}

function readFlag(fs, file) {
  try { return fs.readFileSync(file, 'utf8').trim().toLowerCase(); } catch (_) { return null; }
}

function sanitizeName(name) {
  return String(name).replace(/[^A-Za-z0-9._-]+/g, '-').replace(/^[.-]+/, '').slice(0, 80) || 'session';
}

function todayStamp(date) {
  const d = date || new Date();
  const p = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}`;
}

// Decide whether capture is on, in which mode, and where it writes.
function resolveConfig({ env, fs, os, path, ppid, now }) {
  const baseDir = baseDirFrom(env, os, path);
  const flag = readFlag(fs, path.join(baseDir, 'enable'));
  const envValue = String(env.ZALOR_CAPTURE || '').trim().toLowerCase();
  const enabled = envValue === '1' || envValue === 'raw' || envValue === 'true' || flag !== null;
  if (!enabled) return { enabled: false };
  const raw = envValue === 'raw' || env.ZALOR_CAPTURE_RAW === '1' || flag === 'raw';
  // Renderers of one Electron launch share the zygote as parent, so the parent
  // pid groups the windows of one run when no explicit session name is given.
  const session = sanitizeName(env.ZALOR_CAPTURE_SESSION || `auto-${todayStamp(now)}-p${ppid}`);
  const scrubFile = env.ZALOR_CAPTURE_SCRUB_FILE || path.join(baseDir, 'scrub.txt');
  let scrub = [];
  try {
    scrub = fs.readFileSync(scrubFile, 'utf8').split(/\r?\n/).map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));
  } catch (_) { /* optional */ }
  return { enabled: true, mode: raw ? 'raw' : 'redact', baseDir, session, sessionDir: path.join(baseDir, session), scrub };
}

function ensurePrivateDir(fs, dir) {
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  fs.chmodSync(dir, 0o700);
}

// One salt per session dir, shared by every process of the capture. Created
// atomically: write a temp file, then link() it into place (fails if another
// process won the race, in which case we read theirs).
function loadOrCreateSalt({ fs, path, crypto, sessionDir }) {
  const saltFile = path.join(sessionDir, 'salt');
  try {
    const existing = fs.readFileSync(saltFile);
    if (existing.length >= 16) return existing;
  } catch (error) { if (error.code !== 'ENOENT') throw error; }
  const salt = crypto.randomBytes(32);
  const tmp = path.join(sessionDir, `.salt.${process.pid}.${crypto.randomBytes(4).toString('hex')}`);
  fs.writeFileSync(tmp, salt, { mode: 0o600, flag: 'wx' });
  try {
    fs.linkSync(tmp, saltFile);
  } catch (error) {
    if (error.code !== 'EEXIST') throw error;
  } finally {
    try { fs.unlinkSync(tmp); } catch (_) { /* ignore */ }
  }
  return fs.readFileSync(saltFile);
}

function writeMetaOnce({ fs, path, sessionDir, mode }) {
  const file = path.join(sessionDir, 'meta.json');
  const meta = { schema: 1, capture_version: CAPTURE_VERSION, mode, created: new Date().toISOString() };
  try {
    fs.writeFileSync(file, JSON.stringify(meta, null, 2) + '\n', { mode: 0o600, flag: 'wx' });
  } catch (error) {
    if (error.code !== 'EEXIST') throw error;
  }
}

// Binary response bodies (`body_bin: {$b64, len}`, e.g. Sync V2 batch files).
// Raw mode: the bytes go to `<session>/bodies/<name>.bin` (dir 0700, file
// 0600) and the event keeps `body_bin: {file, len, sha256[, truncated]}`.
// Redact mode: nothing is written; the event is left for redact.js, which
// keeps only `{len, hmac}`. Returns the (possibly new) event.
function storeBinaryBody({ fs, path, crypto, sessionDir, mode, name, event }) {
  const bin = event && event.body_bin;
  if (mode !== 'raw' || !bin || typeof bin.$b64 !== 'string') return event;
  const buf = Buffer.from(bin.$b64, 'base64');
  const dir = path.join(sessionDir, 'bodies');
  ensurePrivateDir(fs, dir);
  const rel = `bodies/${sanitizeName(name)}.bin`;
  const fd = fs.openSync(path.join(sessionDir, rel), 'w', 0o600);
  try {
    fs.fchmodSync(fd, 0o600);
    fs.writeSync(fd, buf);
  } finally {
    fs.closeSync(fd);
  }
  const ref = { file: rel, len: typeof bin.len === 'number' ? bin.len : buf.length, stored: buf.length, sha256: crypto.createHash('sha256').update(buf).digest('hex') };
  if (bin.truncated) ref.truncated = true;
  return Object.assign({}, event, { body_bin: ref });
}

// Builds the writer used by the exposed sink. `deps` is injectable for tests.
function createSink({ config, page, pid, deps }) {
  const { fs, path, crypto, redact } = deps;
  ensurePrivateDir(fs, config.baseDir);
  ensurePrivateDir(fs, config.sessionDir);
  writeMetaOnce({ fs, path, sessionDir: config.sessionDir, mode: config.mode });
  const salt = config.mode === 'redact' ? loadOrCreateSalt({ fs, path, crypto, sessionDir: config.sessionDir }) : null;
  const redactor = redact.createRedactor({ salt, mode: config.mode, scrub: config.scrub });
  const file = path.join(config.sessionDir, `${sanitizeName(page)}-${pid}.jsonl`);
  const fd = fs.openSync(file, 'a', 0o600);
  fs.fchmodSync(fd, 0o600);
  let localSeq = 0;
  let closed = false;

  function writeEvent(event) {
    const wseq = ++localSeq;
    let ev = Object.assign({}, event, { pid, wseq });
    if (ev.body_bin) ev = storeBinaryBody({ fs, path, crypto, sessionDir: config.sessionDir, mode: config.mode, name: `${sanitizeName(page)}-${pid}-${wseq}`, event: ev });
    const out = redactor.redactEvent(ev);
    fs.writeSync(fd, JSON.stringify(out) + '\n');
  }

  function write(text) {
    if (closed) return 0;
    let count = 0;
    for (const line of String(text).split('\n')) {
      if (!line) continue;
      let event;
      try { event = JSON.parse(line); } catch (error) {
        event = { v: 1, kind: 'capture.error', where: 'sink.parse', error: String(error && error.message), len: line.length };
      }
      try { writeEvent(event); count++; } catch (error) {
        try { writeEvent({ v: 1, kind: 'capture.error', where: 'sink.write', error: String(error && error.message) }); } catch (_) { /* give up */ }
      }
    }
    return count;
  }

  function close() {
    if (closed) return;
    closed = true;
    try { fs.closeSync(fd); } catch (_) { /* ignore */ }
  }

  return { file, write, close, mode: config.mode, session: config.session, redactor };
}

// Entry point used inside the preload. Never throws into Zalo's preload.
function install({ require: req, window: win, process: proc }) {
  try {
    const fs = req('fs');
    const os = req('os');
    const path = req('path');
    const crypto = req('crypto');
    const redact = req('./redact');
    const config = resolveConfig({ env: proc.env, fs, os, path, ppid: proc.ppid });
    if (!config.enabled) return null;
    let page = 'unknown';
    try { page = path.basename(new URL(win.location.href).pathname).replace(/\.html$/, '') || 'unknown'; } catch (_) { /* ignore */ }
    const sink = createSink({ config, page, pid: proc.pid, deps: { fs, path, crypto, redact } });
    sink.write(JSON.stringify({
      v: 1, kind: 'capture.start', t: Date.now(), ctx: page, source: 'preload', mode: config.mode,
      session: config.session, capture_version: CAPTURE_VERSION,
      versions: { electron: proc.versions && proc.versions.electron, chrome: proc.versions && proc.versions.chrome }
    }));
    const api = {
      enabled: true,
      mode: config.mode,
      session: config.session,
      version: CAPTURE_VERSION,
      write: (text) => { try { return sink.write(text); } catch (_) { return 0; } }
    };
    try { win.addEventListener('unload', () => sink.close()); } catch (_) { /* ignore */ }
    const { contextBridge } = req('electron');
    if (contextBridge && typeof contextBridge.exposeInMainWorld === 'function') {
      contextBridge.exposeInMainWorld(SINK_GLOBAL, api);
    } else {
      win[SINK_GLOBAL] = api;
    }
    return api;
  } catch (error) {
    try { console.error('[zalor-capture] preload sink disabled:', error && error.message); } catch (_) { /* ignore */ }
    return null;
  }
}

module.exports = { CAPTURE_VERSION, SINK_GLOBAL, resolveConfig, loadOrCreateSalt, createSink, install, baseDirFrom, sanitizeName, storeBinaryBody };
