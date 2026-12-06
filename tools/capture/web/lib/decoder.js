'use strict';

// Independent decoder for Zalo websocket frames, used by the web launcher as a
// cross-check of what the client itself decrypts (the page hooks record that
// through SubtleCrypto). Follows docs/re/pc-network.md §3.1 and
// docs/re/prior-art.md §4.2:
//
//   offset 0  u8      version
//   offset 1  u16 LE  cmd
//   offset 3  u8      subCmd
//   offset 4  ...     UTF-8 JSON {error_code, key?, encrypt, data}
//
//   encrypt 0: data is a JSON value
//   encrypt 1: base64(data) -> inflate
//   encrypt 2: base64(urldecode(data)) = iv[0:16] | aad[16:32] | ct|tag[32:]
//              -> AES-GCM(key = base64dec(AUTHEN key)) -> inflate
//   encrypt 3: as 2, without inflate
//
// The result has the same shape as the desktop hook's `decoded` field
// (ok, stage, encrypt, error_code, has_key, codec, iv_hex, aad_hex,
// decoded_text, error), so tools/capture/to_fixtures reads it unchanged.
// Everything is synchronous (node:zlib, node:crypto).

const zlib = require('zlib');
const crypto = require('crypto');

function parseHeader(buf) {
  if (!buf || buf.length < 4) return null;
  return { version: buf[0], cmd: buf[1] | (buf[2] << 8), subCmd: buf[3] };
}

// pako.inflate defaults to zlib, ctdozlite saw gzip. Sniff gzip first, then try
// zlib, raw deflate. The codec names match the desktop hook's.
function inflateAny(buf) {
  const order = buf.length >= 2 && buf[0] === 0x1f && buf[1] === 0x8b
    ? ['gzip', 'deflate', 'deflate-raw']
    : ['deflate', 'deflate-raw', 'gzip'];
  let last = null;
  for (const codec of order) {
    try {
      const out = codec === 'gzip' ? zlib.gunzipSync(buf) : codec === 'deflate' ? zlib.inflateSync(buf) : zlib.inflateRawSync(buf);
      return { codec, bytes: out };
    } catch (error) { last = error; }
  }
  throw last || new Error('inflate failed');
}

function gcmDecrypt(keyB64, blob) {
  const key = Buffer.from(keyB64, 'base64');
  if (![16, 24, 32].includes(key.length)) throw Object.assign(new Error(`key length ${key.length}`), { stage: 'key' });
  const iv = blob.subarray(0, 16);
  const aad = blob.subarray(16, 32);
  const body = blob.subarray(32);
  const ct = body.subarray(0, body.length - 16);
  const tag = body.subarray(body.length - 16);
  const d = crypto.createDecipheriv(`aes-${key.length * 8}-gcm`, key, iv, { authTagLength: 16 });
  d.setAAD(aad);
  d.setAuthTag(tag);
  return Buffer.concat([d.update(ct), d.final()]);
}

// Decode one payload (the JSON after the 4-byte header). `state` is per socket
// and keeps the AUTHEN key ({key}).
function decodePayload(text, state) {
  let env;
  try { env = JSON.parse(text); } catch (e) { return { ok: false, stage: 'envelope', error: String(e.message) }; }
  const info = { ok: false, encrypt: env && env.encrypt, error_code: env && env.error_code };
  if (env && typeof env.key === 'string') { state.key = env.key; info.has_key = true; }
  if (!env || typeof env !== 'object' || env.data === undefined || env.data === null) { info.ok = true; info.stage = 'no-data'; return info; }
  const enc = env.encrypt;
  if (enc === 0 || enc === undefined) { info.ok = true; info.stage = 'inline'; return info; }
  let bytes;
  if (enc === 1) {
    try {
      const r = inflateAny(Buffer.from(String(env.data), 'base64'));
      info.codec = r.codec;
      bytes = r.bytes;
    } catch (e) { return Object.assign(info, { stage: 'inflate', error: String(e.message) }); }
  } else if (enc === 2 || enc === 3) {
    if (!state.key) return Object.assign(info, { stage: 'key', error: 'no cipher key yet' });
    let blob;
    try { blob = Buffer.from(decodeURIComponent(String(env.data)), 'base64'); } catch (e) { return Object.assign(info, { stage: 'base64', error: String(e.message) }); }
    if (blob.length < 48) return Object.assign(info, { stage: 'length', error: 'blob < 48 bytes' });
    info.iv_hex = blob.subarray(0, 16).toString('hex');
    info.aad_hex = blob.subarray(16, 32).toString('hex');
    let pt;
    try { pt = gcmDecrypt(state.key, blob); } catch (e) { return Object.assign(info, { stage: e.stage || 'decrypt', error: String(e.message) }); }
    if (enc === 3) {
      info.codec = 'none';
      bytes = pt;
    } else {
      try {
        const r = inflateAny(pt);
        info.codec = r.codec;
        bytes = r.bytes;
      } catch (e) { return Object.assign(info, { stage: 'inflate', error: String(e.message) }); }
    }
  } else {
    return Object.assign(info, { stage: 'encrypt', error: 'unknown encrypt type' });
  }
  info.ok = true;
  info.stage = 'decoded';
  info.decoded_text = bytes.toString('utf8');
  return info;
}

// Full frame: header + payload text + (for incoming frames) the decode.
function decodeFrame(buf, state, dir) {
  const header = parseHeader(buf);
  const out = { header, payload_text: buf.length > 4 ? buf.subarray(4).toString('utf8') : '' };
  if (dir === 'in' && header) out.decoded = out.payload_text ? decodePayload(out.payload_text, state) : { ok: true, stage: 'empty' };
  return out;
}

module.exports = { parseHeader, inflateAny, decodePayload, decodeFrame, gcmDecrypt };
