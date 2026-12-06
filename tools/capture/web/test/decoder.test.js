'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const zlib = require('zlib');
const { parseHeader, decodePayload, decodeFrame, inflateAny } = require('../lib/decoder');
const { frame, gcm, WS_KEY } = require('./helpers/server');

test('header is u8 version, u16 LE cmd, u8 subCmd', () => {
  assert.deepEqual(parseHeader(frame(501, 3, {})), { version: 1, cmd: 501, subCmd: 3 });
  assert.deepEqual(parseHeader(Buffer.from([1, 0x02, 0x00, 1])), { version: 1, cmd: 2, subCmd: 1 });
  assert.deepEqual(parseHeader(Buffer.from([1, 0x58, 0x02, 0])), { version: 1, cmd: 600, subCmd: 0 });
  assert.equal(parseHeader(Buffer.from([1, 2])), null);
});

test('inflate sniffs gzip and falls back zlib -> raw', () => {
  const s = Buffer.from('{"a":1}');
  assert.equal(inflateAny(zlib.deflateSync(s)).codec, 'deflate');
  assert.equal(inflateAny(zlib.gzipSync(s)).codec, 'gzip');
  assert.equal(inflateAny(zlib.deflateRawSync(s)).codec, 'deflate-raw');
  assert.equal(inflateAny(zlib.deflateRawSync(s)).bytes.toString(), '{"a":1}');
  assert.throws(() => inflateAny(Buffer.from('not compressed at all')));
});

test('AUTHEN key, then encrypt 0, 1, 2 and 3', () => {
  const state = { key: null };
  const auth = decodePayload(JSON.stringify({ error_code: 0, key: WS_KEY, encrypt: 0, data: {} }), state);
  assert.equal(auth.ok, true);
  assert.equal(auth.has_key, true);
  assert.equal(auth.stage, 'inline');
  assert.equal(state.key, WS_KEY);

  const inner = JSON.stringify({ msgs: [{ msgId: '1', content: 'hi' }] });
  const e1 = decodePayload(JSON.stringify({ encrypt: 1, data: zlib.deflateSync(inner).toString('base64') }), state);
  assert.deepEqual([e1.ok, e1.stage, e1.codec, e1.decoded_text], [true, 'decoded', 'deflate', inner]);

  const e2 = decodePayload(JSON.stringify({ encrypt: 2, data: gcm(zlib.gzipSync(inner)) }), state);
  assert.equal(e2.ok, true, e2.error);
  assert.equal(e2.codec, 'gzip');
  assert.equal(e2.decoded_text, inner);
  assert.match(e2.iv_hex, /^[0-9a-f]{32}$/);
  assert.match(e2.aad_hex, /^[0-9a-f]{32}$/);

  const e3 = decodePayload(JSON.stringify({ encrypt: 3, data: gcm(Buffer.from(inner)) }), state);
  assert.deepEqual([e3.ok, e3.codec, e3.decoded_text], [true, 'none', inner]);

  assert.deepEqual(decodePayload('{"error_code":0}', state), { ok: true, encrypt: undefined, error_code: 0, stage: 'no-data' });
});

test('failures carry a stage', () => {
  const inner = Buffer.from('{}');
  assert.equal(decodePayload('not json', {}).stage, 'envelope');
  assert.equal(decodePayload(JSON.stringify({ encrypt: 2, data: gcm(inner) }), { key: null }).stage, 'key');
  assert.equal(decodePayload(JSON.stringify({ encrypt: 2, data: 'AAAA' }), { key: WS_KEY }).stage, 'length');
  const wrongKey = Buffer.alloc(32, 1).toString('base64');
  const bad = decodePayload(JSON.stringify({ encrypt: 2, data: gcm(zlib.deflateSync(inner)) }), { key: wrongKey });
  assert.deepEqual([bad.ok, bad.stage], [false, 'decrypt']);
  assert.equal(decodePayload(JSON.stringify({ encrypt: 2, data: gcm(Buffer.from('plain, not deflated')) }), { key: WS_KEY }).stage, 'inflate');
  assert.equal(decodePayload(JSON.stringify({ encrypt: 2, data: gcm(inner) }), { key: Buffer.alloc(5).toString('base64') }).stage, 'key');
  assert.equal(decodePayload(JSON.stringify({ encrypt: 9, data: 'x' }), {}).stage, 'encrypt');
});

test('decodeFrame decodes incoming frames only', () => {
  const state = { key: null };
  const a = decodeFrame(frame(1, 1, { key: WS_KEY, encrypt: 0, data: {} }), state, 'in');
  assert.equal(a.header.cmd, 1);
  assert.equal(a.decoded.has_key, true);
  const out = decodeFrame(frame(2, 1, { eventId: 5 }), state, 'out');
  assert.equal(out.decoded, undefined);
  assert.equal(out.payload_text, '{"eventId":5}');
  const empty = decodeFrame(Buffer.from([1, 2, 0, 1]), state, 'in');
  assert.deepEqual(empty.decoded, { ok: true, stage: 'empty' });
});
