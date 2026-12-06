#!/usr/bin/env node
'use strict';

// Re-applies the current redaction policy (lib/redact.js) to an existing
// capture session and writes the result to a new directory. Use it to check a
// policy change against a real capture (then run `to_fixtures scan` on the
// output), or to upgrade an old redacted capture before review.
//
//   node tools/capture/re-redact.js SESSION_DIR OUT_DIR
//
// The session's own salt is loaded through lib/sink-preload.js, so existing
// placeholders and new ones stay linkable; it is never printed or copied. A raw
// session (no salt) gets a fresh salt in OUT_DIR. Only counts are printed.
// OUT_DIR must not exist or be empty; it is created 0700 with 0600 files.
// Binary bodies (bodies/*.bin of raw sessions) are not copied.

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const redact = require('./lib/redact');
const sinkLib = require('./lib/sink-preload');

function readScrub(sessionDir, env) {
  const file = env.ZALOR_CAPTURE_SCRUB_FILE || path.join(path.dirname(sessionDir), 'scrub.txt');
  try {
    return fs.readFileSync(file, 'utf8').split(/\r?\n/).map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));
  } catch (_) { return []; }
}

function reRedact(src, out, { env = process.env } = {}) {
  src = path.resolve(src);
  out = path.resolve(out);
  if (!fs.statSync(src).isDirectory()) throw new Error(`not a directory: ${src}`);
  if (out === src || out.startsWith(src + path.sep)) throw new Error('OUT_DIR must be outside the session');
  if (fs.existsSync(out) && fs.readdirSync(out).length) throw new Error(`OUT_DIR is not empty: ${out}`);
  fs.mkdirSync(out, { recursive: true, mode: 0o700 });
  fs.chmodSync(out, 0o700);

  let meta = {};
  try { meta = JSON.parse(fs.readFileSync(path.join(src, 'meta.json'), 'utf8')); } catch (_) { /* optional */ }
  const hasSalt = fs.existsSync(path.join(src, 'salt'));
  const salt = sinkLib.loadOrCreateSalt({ fs, path, crypto, sessionDir: hasSalt ? src : out });
  const redactor = redact.createRedactor({ salt, mode: 'redact', scrub: readScrub(src, env) });

  const newMeta = Object.assign({}, meta, { mode: 'redact', re_redacted: { from_mode: meta.mode || null, at: new Date().toISOString(), salt: hasSalt ? 'session' : 'new' } });
  fs.writeFileSync(path.join(out, 'meta.json'), JSON.stringify(newMeta, null, 2) + '\n', { mode: 0o600, flag: 'wx' });

  const stats = { files: 0, records: 0, errors: 0, binary_bodies_dropped: 0 };
  for (const name of fs.readdirSync(src).filter((n) => n.endsWith('.jsonl')).sort()) {
    const lines = fs.readFileSync(path.join(src, name), 'utf8').split('\n');
    const fd = fs.openSync(path.join(out, name), 'wx', 0o600);
    try {
      for (const line of lines) {
        if (!line.trim()) continue;
        let ev;
        try { ev = JSON.parse(line); } catch (_) { stats.errors++; continue; }
        if (ev && ev.body_bin && typeof ev.body_bin.file === 'string') {
          // A raw .bin reference: keep size only, the file is not copied.
          ev = Object.assign({}, ev, { body_bin: { $redacted: 'bytes', len: ev.body_bin.len, hmac: redactor.hmac('bytes:' + (ev.body_bin.sha256 || '')) } });
          stats.binary_bodies_dropped++;
        }
        let red;
        try { red = redactor.redactEvent(ev); } catch (e) {
          stats.errors++;
          red = { v: 1, kind: 'capture.error', where: 're-redact', error: String(e && e.message) };
        }
        fs.writeSync(fd, JSON.stringify(red) + '\n');
        stats.records++;
      }
    } finally {
      fs.closeSync(fd);
    }
    stats.files++;
  }
  return stats;
}

if (require.main === module) {
  const args = process.argv.slice(2);
  if (args.length !== 2 || args.some((a) => a === '-h' || a === '--help')) {
    process.stderr.write('usage: node re-redact.js SESSION_DIR OUT_DIR\n');
    process.exit(args.length === 2 ? 0 : 2);
  }
  try {
    const s = reRedact(args[0], args[1]);
    process.stdout.write(`files ${s.files}, records ${s.records}, errors ${s.errors}, binary bodies dropped ${s.binary_bodies_dropped}\n`);
    process.exit(s.errors ? 1 : 0);
  } catch (e) {
    process.stderr.write(`re-redact: ${e.message}\n`);
    process.exit(1);
  }
}

module.exports = { reRedact };
