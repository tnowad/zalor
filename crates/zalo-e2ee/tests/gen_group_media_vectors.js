// Generates tests/group_media_vectors.json by running the sender-key (group) cipher and the
// attachment cipher of the official Zalo PC client in Node. Their code is not in the libsignal
// file but in the renderer bundle (`app/pc-dist/compact-app-pc.<hash>.js` of a local install):
// this script cuts the relevant classes out of the bundle at run time and evaluates them with
// small stubs for the logger and webpack helpers. Nothing from the bundle is copied; only the
// resulting bytes are written.
//
//   node crates/zalo-e2ee/tests/gen_group_media_vectors.js \
//        /path/to/compact-app-pc.<hash>.js /path/to/libsignal-protocol.static.js \
//        > crates/zalo-e2ee/tests/group_media_vectors.json
//
// Randomness is a per-party SHA-256 counter stream (as in gen_vectors.js), so runs repeat.
'use strict';
const fs = require('fs');
const vm = require('vm');
const nodeCrypto = require('crypto');

const [bundlePath, libPath] = process.argv.slice(2);
if (!bundlePath || !libPath) {
  console.error('usage: node gen_group_media_vectors.js <compact-app-pc.js> <libsignal-protocol.static.js>');
  process.exit(2);
}

const hex = (b) => Buffer.from(b instanceof ArrayBuffer ? new Uint8Array(b) : b).toString('hex');

let party = 'none';
const counters = {};
function nextBytes(n) {
  const out = Buffer.alloc(n);
  let off = 0;
  while (off < n) {
    counters[party] = (counters[party] || 0) + 1;
    const block = nodeCrypto.createHash('sha256').update(`${party}:${counters[party]}`).digest();
    off += block.copy(out, off);
  }
  return out;
}
globalThis.window = globalThis;
const fakeCrypto = {
  subtle: nodeCrypto.webcrypto.subtle,
  getRandomValues(arr) {
    const bytes = nextBytes(arr.byteLength);
    new Uint8Array(arr.buffer, arr.byteOffset, arr.byteLength).set(bytes);
    return arr;
  },
};
Object.defineProperty(globalThis, 'crypto', { value: fakeCrypto, configurable: true, writable: true });
globalThis.btoa = (s) => Buffer.from(s, 'binary').toString('base64');
globalThis.atob = (s) => Buffer.from(s, 'base64').toString('binary');
vm.runInThisContext(fs.readFileSync(libPath, 'utf8'), { filename: 'libsignal-protocol.static.js' });

const bundle = fs.readFileSync(bundlePath, 'utf8');
function cut(startMarker, endMarker) {
  const s = bundle.indexOf(startMarker);
  const e = bundle.indexOf(endMarker, s);
  if (s < 0 || e < 0) throw new Error(`marker not found: ${startMarker} / ${endMarker}`);
  return bundle.slice(s, e + endMarker.length);
}
// A webpack module body `"<id>":function(e,t,n){...}` by brace matching (strings skipped).
function moduleBody(id) {
  const head = `${id}:function(`;
  const quoted = `"${id}":function(`;
  let s = bundle.indexOf(quoted);
  if (s < 0) s = bundle.indexOf(`,${head}`);
  if (s < 0) throw new Error(`module ${id} not found`);
  const open = bundle.indexOf('{', s);
  let depth = 0;
  let q = null;
  for (let i = open; i < bundle.length; i++) {
    const c = bundle[i];
    if (q) {
      if (c === '\\') i++;
      else if (c === q) q = null;
      continue;
    }
    if (c === '"' || c === "'" || c === '`') q = c;
    else if (c === '{') depth++;
    else if (c === '}' && --depth === 0) {
      const params = bundle.slice(bundle.indexOf('(', s) + 1, bundle.indexOf(')', s));
      return { params: params.split(','), body: bundle.slice(open + 1, i) };
    }
  }
  throw new Error(`module ${id} unterminated`);
}
function runModule(id, requireMap) {
  const { params, body } = moduleBody(id);
  const exports = {};
  const mod = { exports };
  const req = (name) => {
    if (!(name in requireMap)) throw new Error(`module ${id} requires ${name}`);
    return requireMap[name];
  };
  req.d = (t, name, get) => Object.defineProperty(t, name, { enumerable: true, get });
  req.r = () => {};
  req.n = (m) => () => m;
  new Function(...params, body)(mod, exports, req);
  return mod.exports;
}

const noLog = { zsymb() {} };
const loggerStubs = {
  m: { ModuleContainer: { resolve: () => ({ createZLogger: () => noLog }) } },
  p: { ZLoggerFactory: {} },
};

async function groupVectors() {
  // The sender-key classes: from the message base class to the record class.
  const code = cut('class yt{serialize()', 'var tn=en;');
  class De extends Error {
    constructor(code) { super(`group error ${code}`); this.code = code; }
  }
  const Me = new Proxy({}, { get: (_, k) => k });
  const mt = { a: class { start() {} done() {} isWaitingFor() { return false; } async wait() {} } };
  const factory = new Function('m', 'p', 'a', 'r', 'De', 'Me', 'mt',
    `${code}\nreturn { Pt, Zt, tn, Mt, Ft, Ct };`);
  const g = factory(loggerStubs.m, loggerStubs.p, () => ({}),
    { a: (...o) => Object.assign({}, ...o) }, De, Me, mt);

  class MemStore {
    constructor() { this.records = new Map(); }
    async loadSenderKey(n) { return this.loadSenderKeySync(n); }
    loadSenderKeySync(n) {
      const k = n.toString();
      if (!this.records.has(k)) this.records.set(k, new g.tn());
      return this.records.get(k);
    }
    storeSenderKey(n, r) { this.records.set(n.toString(), r); }
  }
  const name = { toString: () => 'g42::1001_2::2', hashCode: () => 0 };

  party = 'sender';
  const alice = new MemStore();
  const dist = await new g.Pt(alice).create(name);
  const distBytes = dist.serialize();
  const state = alice.loadSenderKeySync(name).getSenderKeyStates()[0];
  const cipherA = new g.Zt(alice, name);
  const texts = ['hello group', 'xin chào nhóm', '', 'fourth'];
  const messages = [];
  for (const text of texts) {
    const m = await cipherA.encrypt(Buffer.from(text, 'utf8'));
    messages.push({ text, message: hex(m) });
  }

  party = 'receiver';
  const bob = new MemStore();
  await new g.Pt(bob).process(name, new g.Mt(distBytes));
  const cipherB = new g.Zt(bob, name);
  for (const i of [1, 0, 3, 2]) {
    const pt = await cipherB.decrypt(Buffer.from(messages[i].message, 'hex'));
    if (Buffer.from(pt).toString('utf8') !== texts[i]) throw new Error('group decrypt mismatch');
  }
  // Zalo's check: a message whose signature was altered still decrypts on PC.
  party = 'sender';
  const extra = Buffer.from(await cipherA.encrypt(Buffer.from('tampered', 'utf8')));
  extra[extra.length - 5] ^= 0x40;
  let pcAccepts = false;
  try {
    pcAccepts = Buffer.from(await cipherB.decrypt(extra)).toString('utf8') === 'tampered';
  } catch (e) {
    pcAccepts = false;
  }
  return {
    key_id: state.getKeyId(),
    chain_key: hex(dist.getChainKey()),
    signing_pub: hex(state.getSigningKeyPublic()),
    signing_priv: hex(state.getSigningKeyPrivate()),
    distribution: hex(distBytes),
    messages,
    tampered: hex(extra),
    pc_accepts_tampered_signature: pcAccepts,
  };
}

function mediaVectors() {
  const enums = runModule('0pOX', {});
  const cipherModule = runModule('8I6r', { '0pOX': enums, HEbw: nodeCrypto, qLo6: {}, IMXC: {} });
  globalThis.$znode = { crypto: nodeCrypto };
  const out = [];
  party = 'media';
  for (const [type, size] of [['linear', 5000], ['linear', 0], ['block', 4096 * 2 + 100]]) {
    const plain = nextBytes(size);
    const key = nextBytes(32);
    const iv = type === 'linear' ? nextBytes(12) : Buffer.concat([nextBytes(12), Buffer.alloc(4)]);
    const k = {
      key, iv, type,
      alg: type === 'linear' ? 'aes-256-gcm' : 'aes-256-ctr',
      blockSize: type === 'block' ? 4096 : undefined,
    };
    const enc = new cipherModule.b(k, 'encrypt');
    // Two updates, as a stream of chunks would come.
    const half = type === 'block' ? 4096 : Math.floor(size / 2);
    const c1 = enc.update(plain.subarray(0, half));
    const c2 = enc.update(plain.subarray(half));
    const tail = enc.end();
    const cipher = Buffer.concat([Buffer.from(c1), Buffer.from(c2)]);
    const tag = type === 'linear' ? Buffer.from(k.tag) : null;
    const dk = { key, iv, type, alg: k.alg, blockSize: k.blockSize, tag: tag || undefined };
    const dec = new cipherModule.b(dk, 'decrypt');
    const back = Buffer.concat([Buffer.from(dec.update(cipher)), Buffer.from(dec.end())]);
    if (!back.equals(plain)) throw new Error(`media round trip failed (${type})`);
    out.push({
      type, plain: hex(plain), key: hex(key), iv: hex(iv),
      tag: tag ? hex(tag) : null, cipher: hex(cipher), end: hex(tail),
      // `generateBase64AesKey(key, iv, tag)`: what goes in `e2esession=`.
      e2esession: Buffer.concat([key, iv, tag || Buffer.alloc(0)]).toString('base64'),
    });
  }
  return out;
}

async function main() {
  const out = { note: 'generated by gen_group_media_vectors.js from the Zalo PC renderer bundle' };
  out.group = await groupVectors();
  out.media = mediaVectors();
  process.stdout.write(JSON.stringify(out, null, 1) + '\n');
}

main().catch((e) => { console.error(e && e.stack || e); process.exit(1); });
