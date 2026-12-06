'use strict';

// Session writer for the web capture.
//
// Same on-disk layout and redaction as the desktop capture
// (tools/capture/README.md §4-5): ~/.local/share/zalor-capture/<session>/ at
// 0700, meta.json, a per-session HMAC salt, one 0600 JSONL file per CDP target.
// Redaction is ../../lib/redact.js, shared with the desktop sink; the salt
// handling and base dir come from ../../lib/sink-preload.js.
//
// Records are held for `delayMs` before they are written, so that events from
// the two sides (CDP Network on one hand, the page hooks through the binding on
// the other) can be linked whichever arrives first:
//   http.request.plain_seq          <- session.encode_aes with cipher == params
//   http.request.encrypt_param_seq  <- api.encrypt_param with sent.params == params
//   session.decode_aes.response_id  <- http.response whose JSON body .data == cipher
// Binary response bodies (`body_bin`) are stored as 0600 .bin files under
// <session>/bodies/ in raw mode and reduced to size and hash in redact mode
// (../../lib/sink-preload.js storeBinaryBody, ../../lib/redact.js).
// The web-only redaction rules of the smoke run (data: URIs, `viewer_key`, the
// QR session `code`) now live in ../../lib/redact.js.
// `seq` is assigned when a record arrives (per file), so links always point to
// records in the same file, as to_fixtures expects.

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const redact = require('../../lib/redact');
const sinkLib = require('../../lib/sink-preload');

const CAPTURE_VERSION = 1;
const ENVELOPE = new Set(['v', 't', 'seq', 'ctx', 'kind', 'source', 'target']);

class LinkIndex {
  constructor(cap) { this.cap = cap; this.map = new Map(); }
  set(k, v) {
    if (typeof k !== 'string' || !k) return;
    this.map.set(k, v);
    if (this.map.size > this.cap) this.map.delete(this.map.keys().next().value);
  }
  get(k) { return typeof k === 'string' ? this.map.get(k) : undefined; }
}

function queryValue(pairs, name) {
  if (!Array.isArray(pairs)) return null;
  for (const p of pairs) if (Array.isArray(p) && p[0] === name) return p[1];
  return null;
}

function readScrub(baseDir, env) {
  const file = env.ZALOR_CAPTURE_SCRUB_FILE || path.join(baseDir, 'scrub.txt');
  try {
    return fs.readFileSync(file, 'utf8').split(/\r?\n/).map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));
  } catch (_) { return []; }
}

function openSession({ session, mode, baseDir, env = process.env, extraMeta = {} }) {
  if (mode !== 'redact' && mode !== 'raw') throw new Error('mode must be redact or raw');
  const base = baseDir || sinkLib.baseDirFrom(env, require('os'), path);
  const name = sinkLib.sanitizeName(session);
  const sessionDir = path.join(base, name);
  for (const d of [base, sessionDir]) {
    fs.mkdirSync(d, { recursive: true, mode: 0o700 });
    fs.chmodSync(d, 0o700);
  }
  const metaFile = path.join(sessionDir, 'meta.json');
  if (fs.existsSync(metaFile)) {
    const old = JSON.parse(fs.readFileSync(metaFile, 'utf8'));
    if (old.mode && old.mode !== mode) throw new Error(`session ${name} already exists in ${old.mode} mode; use another --session`);
  } else {
    const meta = Object.assign({ schema: 1, capture_version: CAPTURE_VERSION, mode, source: 'web', created: new Date().toISOString() }, extraMeta);
    fs.writeFileSync(metaFile, JSON.stringify(meta, null, 2) + '\n', { mode: 0o600, flag: 'wx' });
  }
  const salt = mode === 'redact' ? sinkLib.loadOrCreateSalt({ fs, path, crypto, sessionDir }) : null;
  const scrub = readScrub(base, env);
  return { session: name, sessionDir, baseDir: base, mode, salt, scrub };
}

function createWriter({ sessionDir, mode, salt, scrub = [], delayMs = 1500, onRecord = null, now = Date.now }) {
  const redactor = redact.createRedactor({ salt, mode, scrub });
  const files = new Map(); // target.key -> file state
  const queue = [];
  let closed = false;
  const counts = new Map();
  const decodeStats = { ok: 0, failed: 0, stages: new Map() };
  const hookFns = new Map(); // fn -> Set(ctx)

  function fileFor(target) {
    let f = files.get(target.key);
    if (f) return f;
    const label = sinkLib.sanitizeName(`${target.type}-${target.shortId}`);
    const file = path.join(sessionDir, `${label}.jsonl`);
    const fd = fs.openSync(file, 'a', 0o600);
    fs.fchmodSync(fd, 0o600);
    f = {
      file, fd, seq: 0, records: 0,
      links: { encode: new LinkIndex(4000), encryptParam: new LinkIndex(1000), response: new LinkIndex(4000) }
    };
    files.set(target.key, f);
    return f;
  }

  function ctxOf(target) {
    let host = '';
    try { host = new URL(target.url).host; } catch (_) { /* about:blank etc. */ }
    return host ? `${target.type}:${host}` : target.type;
  }

  function index(f, kind, fields, seq) {
    if (kind === 'session.encode_aes' && typeof fields.cipher === 'string') f.links.encode.set(fields.cipher, seq);
    else if (kind === 'api.encrypt_param' && fields.sent && typeof fields.sent.params === 'string') f.links.encryptParam.set(fields.sent.params, seq);
    else if (kind === 'http.response' && typeof fields.body_text === 'string' && fields.body_text.trimStart().charAt(0) === '{') {
      try {
        const j = JSON.parse(fields.body_text);
        if (j && typeof j.data === 'string') {
          f.links.response.set(j.data, fields.id);
          // The client may hand decodeAES the URL-decoded form.
          let dec = j.data;
          try { dec = decodeURIComponent(j.data); } catch (_) { /* keep */ }
          if (dec !== j.data) f.links.response.set(dec, fields.id);
        }
      } catch (_) { /* not JSON */ }
    }
  }

  function link(f, kind, fields) {
    if (kind === 'http.request') {
      const p = queryValue(fields.query, 'params') || (fields.body ? queryValue(fields.body.form, 'params') : null);
      if (p) {
        const enc = f.links.encode.get(p);
        if (enc !== undefined) fields.plain_seq = enc;
        const ep = f.links.encryptParam.get(p);
        if (ep !== undefined) fields.encrypt_param_seq = ep;
      }
    } else if (kind === 'session.decode_aes' && fields.response_id === undefined) {
      let rid = f.links.response.get(fields.cipher);
      if (rid === undefined && typeof fields.cipher === 'string') {
        try { rid = f.links.response.get(decodeURIComponent(fields.cipher)); } catch (_) { /* keep */ }
      }
      if (rid !== undefined) fields.response_id = rid;
    }
  }

  // `fields` is kept by reference until written, so the mapper can still add
  // to it (late ExtraInfo headers).
  function add(target, kind, fields, t) {
    if (closed) return null;
    const f = fileFor(target);
    const seq = ++f.seq;
    index(f, kind, fields || {}, seq);
    const rec = { target, f, kind, fields: fields || {}, t: t || now(), seq, ctx: ctxOf(target), url: target.url || null, due: now() + delayMs };
    queue.push(rec);
    return rec;
  }

  // An event batch line from the page hooks.
  function addHookEvent(target, ev) {
    if (!ev || typeof ev !== 'object') return null;
    const fields = {};
    for (const [k, v] of Object.entries(ev)) if (!ENVELOPE.has(k)) fields[k] = v;
    if (typeof ev.seq === 'number') fields.hseq = ev.seq;
    if (!fields.via) fields.via = 'hook';
    return add(target, String(ev.kind || 'capture.error'), fields, typeof ev.t === 'number' ? ev.t : now());
  }

  function writeOne(rec) {
    const { f, kind, fields } = rec;
    link(f, kind, fields);
    const out = {
      v: 1, t: rec.t, seq: rec.seq, ctx: rec.ctx, kind, source: 'web',
      target: { type: rec.target.type, id: rec.target.shortId, url: rec.url }
    };
    for (const [k, v] of Object.entries(fields)) if (!ENVELOPE.has(k)) out[k] = v;
    try { Object.defineProperty(fields, '__written', { value: true }); } catch (_) { /* frozen */ }
    let line;
    try {
      const stored = out.body_bin
        ? sinkLib.storeBinaryBody({ fs, path, crypto, sessionDir, mode, name: `${path.basename(f.file, '.jsonl')}-${rec.seq}`, event: out })
        : out;
      line = JSON.stringify(redactor.redactEvent(stored));
    } catch (e) {
      line = JSON.stringify({ v: 1, t: rec.t, seq: rec.seq, ctx: rec.ctx, kind: 'capture.error', source: 'web', where: 'writer.redact:' + kind, error: String(e.message) });
    }
    fs.writeSync(f.fd, line + '\n');
    f.records++;
    counts.set(kind, (counts.get(kind) || 0) + 1);
    if (kind === 'ws.recv' && fields.decoded) {
      if (fields.decoded.ok) decodeStats.ok++; else decodeStats.failed++;
      const s = String(fields.decoded.stage);
      decodeStats.stages.set(s, (decodeStats.stages.get(s) || 0) + 1);
    }
    if (kind === 'hook.installed' && fields.fn) {
      if (!hookFns.has(fields.fn)) hookFns.set(fields.fn, new Set());
      hookFns.get(fields.fn).add(rec.ctx);
    }
    if (onRecord) {
      try { onRecord(out, rec); } catch (_) { /* printing must not break capture */ }
    }
  }

  function tick(force) {
    const t = now();
    let n = 0;
    while (queue.length && (force || queue[0].due <= t)) {
      writeOne(queue.shift());
      n++;
    }
    return n;
  }

  function close() {
    if (closed) return;
    tick(true);
    closed = true;
    for (const f of files.values()) {
      try { fs.closeSync(f.fd); } catch (_) { /* ignore */ }
    }
  }

  function stats() {
    return {
      counts: new Map([...counts.entries()].sort((a, b) => a[0].localeCompare(b[0]))),
      decode: decodeStats,
      hooks: hookFns,
      files: [...files.values()].map((f) => ({ file: f.file, records: f.records }))
    };
  }

  return { add, addHookEvent, tick, close, stats, redactor, pending: () => queue.length };
}

module.exports = { openSession, createWriter, LinkIndex, CAPTURE_VERSION };
