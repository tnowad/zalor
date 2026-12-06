'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const redact = require('../lib/redact');
const sinkLib = require('../lib/sink-preload');
const { reRedact } = require('../re-redact');

test('re-redact applies the current policy with the session salt, writes 0600/0700, never copies the salt', () => {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-rered-'));
  const src = path.join(base, 'sess');
  fs.mkdirSync(src, { mode: 0o700 });
  fs.writeFileSync(path.join(src, 'meta.json'), JSON.stringify({ schema: 1, mode: 'redact' }));
  const salt = sinkLib.loadOrCreateSalt({ fs, path, crypto, sessionDir: src });
  const old = redact.createRedactor({ salt, mode: 'redact' });
  const uid = '7712345678901234567';
  const linked = old.redactEvent({ kind: 'k', plain: { uid } }).plain.uid;
  // An old-policy capture: ids as keys and birthdays were left in clear.
  fs.writeFileSync(path.join(src, 'page-1.jsonl'), JSON.stringify({ v: 1, kind: 'session.decode_aes', plain: JSON.stringify({ data: { profiles: { [uid]: { sdob: '01/02/1990' } } } }) }) + '\n');
  const out = path.join(base, 'out');
  const stats = reRedact(src, out, { env: {} });
  assert.deepEqual([stats.files, stats.records, stats.errors], [1, 1, 0]);
  const text = fs.readFileSync(path.join(out, 'page-1.jsonl'), 'utf8');
  assert.ok(!text.includes(uid) && !text.includes('01/02/1990'));
  const profiles = JSON.parse(JSON.parse(text).plain).data.profiles;
  assert.deepEqual(Object.keys(profiles), [linked], 'same salt: the key links to old placeholders');
  assert.equal(fs.existsSync(path.join(out, 'salt')), false);
  assert.equal(fs.statSync(out).mode & 0o777, 0o700);
  assert.equal(fs.statSync(path.join(out, 'page-1.jsonl')).mode & 0o777, 0o600);
  assert.equal(JSON.parse(fs.readFileSync(path.join(out, 'meta.json'), 'utf8')).re_redacted.salt, 'session');
  assert.throws(() => reRedact(src, out, { env: {} }), /not empty/);
  fs.rmSync(base, { recursive: true, force: true });
});
