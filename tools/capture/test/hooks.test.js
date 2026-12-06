'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const zlib = require('zlib');
const { webcrypto } = require('crypto');
const H = require('../hooks/zalor-capture');

const HOOK_SRC = fs.readFileSync(path.join(__dirname, '..', 'hooks', 'zalor-capture.js'), 'utf8');

function frame(cmd, sub, obj) {
  const body = Buffer.from(JSON.stringify(obj), 'utf8');
  const h = Buffer.from([1, cmd & 0xff, cmd >> 8, sub]);
  return new Uint8Array(Buffer.concat([h, body]));
}

test('websocket header is u8 version, u16 LE cmd, u8 subCmd', () => {
  assert.deepEqual(H.parseWsHeader(frame(501, 3, {})), { version: 1, cmd: 501, subCmd: 3 });
  assert.deepEqual(H.parseWsHeader(new Uint8Array([1, 0x02, 0x00, 1])), { version: 1, cmd: 2, subCmd: 1 });
  assert.equal(H.parseWsHeader(new Uint8Array([1, 2])), null);
});

test('payload decode: encrypt 0, 1 (zlib) and 2/3 (AES-GCM) with the AUTHEN key', async () => {
  const subtle = webcrypto.subtle;
  const state = { key: null };
  const keyBytes = Buffer.alloc(32, 0x11);
  const auth = await H.decodeWsPayload(JSON.stringify({ error_code: 0, key: keyBytes.toString('base64'), encrypt: 0, data: {} }), state, subtle);
  assert.equal(auth.ok, true);
  assert.equal(auth.has_key, true);
  assert.equal(state.key, keyBytes.toString('base64'));

  const inner = JSON.stringify({ msgs: [{ msgId: '1', content: 'hi' }] });
  const e1 = await H.decodeWsPayload(JSON.stringify({ encrypt: 1, data: zlib.deflateSync(inner).toString('base64') }), state, subtle);
  assert.equal(e1.ok, true);
  assert.equal(e1.codec, 'deflate');
  assert.equal(e1.decoded_text, inner);

  const iv = Buffer.alloc(16, 2);
  const aad = Buffer.alloc(16, 3);
  const key = await subtle.importKey('raw', keyBytes, { name: 'AES-GCM' }, false, ['encrypt']);
  async function gcm(pt) {
    const ct = Buffer.from(await subtle.encrypt({ name: 'AES-GCM', iv, additionalData: aad, tagLength: 128 }, key, pt));
    return encodeURIComponent(Buffer.concat([iv, aad, ct]).toString('base64'));
  }
  const e2 = await H.decodeWsPayload(JSON.stringify({ encrypt: 2, data: await gcm(zlib.deflateSync(inner)) }), state, subtle);
  assert.equal(e2.ok, true, e2.error);
  assert.equal(e2.decoded_text, inner);
  assert.equal(e2.iv_hex, iv.toString('hex'));
  const e3 = await H.decodeWsPayload(JSON.stringify({ encrypt: 3, data: await gcm(Buffer.from(inner)) }), state, subtle);
  assert.equal(e3.codec, 'none');
  assert.equal(e3.decoded_text, inner);

  const bad = await H.decodeWsPayload(JSON.stringify({ encrypt: 2, data: 'AAAA' }), state, subtle);
  assert.equal(bad.ok, false);
  const nokey = await H.decodeWsPayload(JSON.stringify({ encrypt: 2, data: await gcm(Buffer.from(inner)) }), { key: null }, subtle);
  assert.equal(nokey.stage, 'key');
});

test('safe() copies bytes, BigInt, errors and cycles into JSON', () => {
  const o = { a: new Uint8Array([1, 2, 3]), b: 10n, e: new Error('x'), n: NaN };
  o.self = o;
  const s = H.safe(o);
  assert.deepEqual(s.a, { $b64: 'AQID', len: 3 });
  assert.deepEqual(s.b, { $bigint: '10' });
  assert.equal(s.e.$error, 'Error');
  assert.equal(s.self, '[cycle]');
  assert.equal(s.n, 'NaN');
  JSON.stringify(s);
});

test('form bodies are split without turning + into spaces', () => {
  const b = H.describeBody('params=AB%2BC%2F%3D&zpw_ver=698');
  assert.deepEqual(b.form, [['params', 'AB+C/='], ['zpw_ver', '698']]);
});

test('wasm export wrapper records (ptr,len) inputs and the retptr record', () => {
  const memory = new WebAssembly.Memory({ initial: 1 });
  const u8 = new Uint8Array(memory.buffer);
  u8.set([9, 8, 7], 1000);
  u8.set([0xaa, 0xbb], 3000);
  const events = [];
  const cap = { emit: (kind, f) => { events.push(Object.assign({ kind }, f)); return events.length; }, error: (w, e) => { throw e; } };
  let sp = 60000;
  const ex = {
    memory,
    __wbindgen_add_to_stack_pointer: (d) => { sp += d; return sp; },
    zprotoSync2EncryptMessage: (retptr, p1, l1, p2, l2) => {
      const dv = new DataView(memory.buffer);
      dv.setInt32(retptr, 3000, true);
      dv.setInt32(retptr + 4, 2, true);
      return undefined;
    },
    other: () => 5
  };
  const w = H.wrapWasmExports(cap, ex, 'libzproto_wasm');
  assert.equal(w.memory, memory);
  assert.equal(w.other, ex.other);
  const r = w.__wbindgen_add_to_stack_pointer(-16);
  w.zprotoSync2EncryptMessage(r, 1000, 3, 1000, 2);
  const ev = events.find((e) => e.kind === 'wasm.call');
  assert.equal(ev.export, 'zprotoSync2EncryptMessage');
  assert.deepEqual(ev.in.map((i) => [i.arg, Buffer.from(i.bytes.$b64, 'base64').toString('hex')]), [[1, '090807'], [3, '0908']]);
  assert.equal(Buffer.from(ev.retptr.bytes.$b64, 'base64').toString('hex'), 'aabb');
});

// ---------------------------------------------------------------- vm run

function makeWindow(lines) {
  class FakeXHR {
    constructor() { this.readyState = 0; this.listeners = {}; this.responseType = ''; }
    open(m, u) { this.m = m; this.u = u; }
    setRequestHeader() {}
    send() {}
    addEventListener(t, f) { (this.listeners[t] = this.listeners[t] || []).push(f); }
    getResponseHeader() { return 'application/json'; }
    finish(status, text) {
      this.readyState = 4; this.status = status; this.responseText = text; this.statusText = 'OK'; this.responseURL = this.u;
      (this.listeners.readystatechange || []).forEach((f) => f());
    }
  }
  const sink = { enabled: true, mode: 'redact', session: 't', write: (t) => { lines.push(...t.split('\n')); } };
  const win = {
    __zalorCaptureSink: sink, XMLHttpRequest: FakeXHR, location: { href: 'file:///app/pc-dist/login.html', pathname: '/app/pc-dist/login.html' },
    URL, TextDecoder, Promise, setTimeout, clearTimeout, Map, WeakSet, Blob, Response, btoa, atob, console, JSON, Math, Date,
    Uint8Array, ArrayBuffer, DataView, Object, Array, String, Number, Error, Symbol, Reflect,
    performance: { timeOrigin: 1, now: () => 1 }, addEventListener() {}
  };
  win.self = win;
  win.window = win;
  return win;
}

const PRE_RUNTIME_CHUNK = `
(this.webpackJsonp = this.webpackJsonp || []).push([[1], {
  API: function (module, exports) {
    class pe {
      static async encryptParam(e, t) { return { params: { zcid: 'ZC', zcid_ext: 'ab12', enc_ver: 'v2', params: 'CIPHER+PARAMS/==', type: 25, client_version: 698, signkey: 'sk' }, enk: 'ENCKEY' }; }
      static decryptResp(e, t) { return t.then(function (r) { r.data = { error_code: 0, data: { chk_wait_scan: 'https://wpa.chat.zalo.me/api/login/waitingScan?a=1' } }; return r; }); }
      static _request(isGet, url) { return 'sent:' + url; }
    }
    exports.default = pe;
  }
}]);`;

const LAZY_CHUNK = `
this.webpackJsonp.push([[2], {
  jDHv: function (module, exports) {
    var registry = {};
    exports.define = function (n) { return { service: n, token: n }; };
    exports.ModuleContainer = { resolve: function (t) { return registry[t.token]; }, resolveToken: function (t) { return registry[t]; }, resolveIfExist: function (t) { return registry[t.token]; } };
    class Sync2 { async encryptMessage(a, b) { return { sessionId: new Uint8Array([1]), ciphertext: new Uint8Array([2, 3]) }; } }
    registry['sync2-proto'] = new Sync2();
    registry['other'] = { foo: function () { return 1; } };
  }
}]);`;

const RUNTIME = `
(function (modules) {
  var installed = {};
  function req(id) {
    if (installed[id]) return installed[id].exports;
    var m = installed[id] = { i: id, l: false, exports: {} };
    modules[id].call(m.exports, m, m.exports, req);
    m.l = true;
    return m.exports;
  }
  req.m = modules; req.c = installed;
  var deferred = [];
  function run() { while (deferred.length) req(deferred.shift()[0]); }
  function jsonp(data) {
    var more = data[1];
    for (var id in more) modules[id] = more[id];
    if (parent) parent(data);
    (data[2] || []).forEach(function (e) { deferred.push(e); });
    run();
  }
  var arr = this.webpackJsonp = this.webpackJsonp || [];
  var parent = arr.push.bind(arr);
  arr.push = jsonp;
  arr = arr.slice();
  for (var i = 0; i < arr.length; i++) jsonp(arr[i]);
  deferred.push(['entry']);
  run();
})({
  entry: function (module, exports, req) { window.__req = req; },
  z0WU: function (module, exports) {
    class Z {
      static getSecretKey() { return 'c2Vzc2lvbmtleQ=='; }
      static encodeAES(s) { return 'ENC(' + s + ')'; }
      static decodeAES(c) { return '{"ok":1}'; }
    }
    exports.default = Z;
  }
});`;

test('page hooks: webpack interception, ParamCipher/session cipher, DI services, XHR linking', async () => {
  const lines = [];
  const win = makeWindow(lines);
  const ctx = vm.createContext(win);
  vm.runInContext(HOOK_SRC, ctx, { filename: 'zalor-capture.js' });
  vm.runInContext(PRE_RUNTIME_CHUNK, ctx);
  vm.runInContext(RUNTIME, ctx);
  await new Promise((r) => setTimeout(r, 5));
  vm.runInContext(LAZY_CHUNK, ctx);

  const result = await vm.runInContext(`(async function () {
    var api = __req('API').default;
    var z = __req('z0WU').default;
    var mc = __req('jDHv').ModuleContainer;
    var enc = await api.encryptParam({ imei: 'IMEI-1', language: 'vi' }, 'reqqr');
    var x = new XMLHttpRequest();
    x.open('GET', 'https://wpa.chat.zalo.me/api/login/reqqr?zpw_ver=698&params=' + encodeURIComponent(enc.params.params));
    x.send();
    x.finish(200, JSON.stringify({ error_code: 0, data: 'RESPCIPHER' }));
    var dec = await api.decryptResp('ENCKEY', Promise.resolve({ status: 200, data: { error_code: 0, data: 'RESPCIPHER' } }));
    var c = z.encodeAES('{"toid":"1"}');
    var y = new XMLHttpRequest();
    y.open('POST', 'https://chat.zalo.me/api/message/sms?zpw_ver=698');
    y.send('params=' + encodeURIComponent(c));
    y.finish(200, JSON.stringify({ error_code: 0, data: 'SMSRESP' }));
    z.decodeAES('SMSRESP');
    api._request(true, 'https://x/y', null, {}, 11133, 0);
    var s = mc.resolve({ token: 'sync2-proto' });
    await s.encryptMessage(new Uint8Array([7]), new Uint8Array([8]));
    mc.resolve({ token: 'other' }).foo();
    var w = new XMLHttpRequest();
    w.open('GET', 'https://wpa.chat.zalo.me/api/login/waitingScan?a=1');
    w.send();
    return { chk: dec.data.data.chk_wait_scan, req: typeof __req };
  })()`, ctx);
  assert.ok(result.chk.includes('waitingScan'));
  await new Promise((r) => setTimeout(r, 300));
  const ev = lines.filter(Boolean).map((l) => JSON.parse(l));
  const kinds = ev.map((e) => e.kind);
  for (const k of ['capture.start', 'api.encrypt_param', 'http.request', 'http.response', 'api.decrypt_resp', 'session.encode_aes', 'session.decode_aes', 'api.request', 'di.call', 'login.step', 'hook.installed']) {
    assert.ok(kinds.includes(k), 'missing ' + k + ' in ' + kinds.join(','));
  }
  const ep = ev.find((e) => e.kind === 'api.encrypt_param');
  assert.equal(ep.api_name, 'reqqr');
  assert.equal(ep.plain.imei, 'IMEI-1');
  assert.equal(ep.enk, 'ENCKEY');
  const reqqr = ev.find((e) => e.kind === 'http.request' && e.path === '/api/login/reqqr');
  assert.equal(reqqr.encrypt_param_seq, ep.seq);
  const encode = ev.find((e) => e.kind === 'session.encode_aes');
  assert.equal(encode.key, 'c2Vzc2lvbmtleQ==');
  const sms = ev.find((e) => e.kind === 'http.request' && e.path === '/api/message/sms');
  assert.equal(sms.plain_seq, encode.seq);
  const decode = ev.find((e) => e.kind === 'session.decode_aes');
  const smsResp = ev.find((e) => e.kind === 'http.response' && e.id === sms.id);
  assert.equal(decode.response_id, smsResp.id);
  const dr = ev.find((e) => e.kind === 'api.decrypt_resp');
  assert.equal(dr.cipher, 'RESPCIPHER');
  assert.equal(dr.envelope.data, 'RESPCIPHER');
  assert.equal(ev.find((e) => e.kind === 'api.request').cmd_id, 11133);
  const di = ev.filter((e) => e.kind === 'di.call');
  assert.equal(di.length, 1, 'only DI targets are wrapped');
  assert.equal(di[0].service, 'sync2-proto');
  assert.deepEqual(di[0].args[0], { $b64: 'Bw==', len: 1 });
  assert.deepEqual(di[0].result.ciphertext, { $b64: 'AgM=', len: 2 });
  const steps = ev.filter((e) => e.kind === 'login.step').map((e) => e.step);
  assert.deepEqual(steps, ['reqqr', 'wait_scan']);
});

test('page hooks are inert without a sink', () => {
  const lines = [];
  const win = makeWindow(lines);
  delete win.__zalorCaptureSink;
  const OrigXHR = win.XMLHttpRequest;
  const sendBefore = OrigXHR.prototype.send;
  const ctx = vm.createContext(win);
  vm.runInContext(HOOK_SRC, ctx);
  assert.equal(win.webpackJsonp, undefined);
  assert.equal(OrigXHR.prototype.send, sendBefore);
  assert.equal(win.__zalorCaptureActive, undefined);
});

test('a late load (runtime already installed) adopts require through a probe chunk', async () => {
  const lines = [];
  const win = makeWindow(lines);
  const ctx = vm.createContext(win);
  vm.runInContext(RUNTIME, ctx);
  vm.runInContext(HOOK_SRC, ctx);
  vm.runInContext(`__req('z0WU').default.encodeAES('{"a":1}')`, ctx);
  await new Promise((r) => setTimeout(r, 300));
  const ev = lines.filter(Boolean).map((l) => JSON.parse(l));
  assert.ok(ev.some((e) => e.kind === 'session.encode_aes'), ev.map((e) => e.kind).join(','));
});

// ------------------------------------------------- websocket and milestones

function runtimeWith(modules) {
  const head = RUNTIME.slice(0, RUNTIME.indexOf('})({'));
  return head + '})({' + modules + '});';
}

function events(lines) {
  return lines.filter(Boolean).map((l) => JSON.parse(l));
}

function fakeWebSocket() {
  return class FakeWS {
    constructor(url) {
      if (String(url).startsWith('bad:')) throw new SyntaxError('invalid url');
      this.url = url; this.readyState = 0; this.protocol = ''; this.listeners = {}; this.sent = [];
    }
    addEventListener(t, f) { (this.listeners[t] = this.listeners[t] || []).push(f); }
    fire(t, ev) { (this.listeners[t] || []).forEach((f) => f(ev || {})); }
    send(d) { this.sent.push(d); }
  };
}

test('websocket hook: hook.installed, ws.connect before the constructor, ctor errors, open/close/error', async () => {
  const lines = [];
  const win = makeWindow(lines);
  const FakeWS = fakeWebSocket();
  FakeWS.OPEN = 1;
  win.WebSocket = FakeWS;
  const ctx = vm.createContext(win);
  vm.runInContext(HOOK_SRC, ctx);
  assert.notEqual(win.WebSocket, FakeWS);
  assert.equal(win.WebSocket.OPEN, 1);
  const out = vm.runInContext(`(function () {
    var ws = new WebSocket('wss://ws1.chat.zalo.me/?zpw_ver=698&t=1');
    var inst = ws instanceof WebSocket;
    ws.readyState = 1;
    ws.fire('open');
    ws.send(new Uint8Array([1, 2, 0, 1, 123, 125]));
    ws.fire('error');
    ws.fire('close', { code: 1006, reason: '', wasClean: false });
    var threw = null;
    try { new WebSocket('bad://x'); } catch (e) { threw = e.name; }
    return { inst: inst, threw: threw };
  })()`, ctx);
  assert.equal(out.inst, true);
  assert.equal(out.threw, 'SyntaxError', 'constructor errors are rethrown');
  await new Promise((r) => setTimeout(r, 300));
  const ev = events(lines);
  const installed = ev.filter((e) => e.kind === 'hook.installed').map((e) => e.fn);
  assert.ok(installed.includes('websocket'), installed.join(','));
  for (const s of ['webpack', 'xhr', 'fetch', 'websocket', 'subtle', 'wasm', 'worker']) {
    assert.ok(installed.includes('step:' + s), 'missing step:' + s);
  }
  // Steps that had nothing to hook say so.
  const fetchStep = ev.find((e) => e.kind === 'hook.installed' && e.fn === 'step:fetch');
  assert.equal(fetchStep.ok, false);
  assert.equal(fetchStep.reason, 'no fetch');
  assert.equal(ev.find((e) => e.fn === 'step:websocket').ok, true);

  const ws = ev.filter((e) => e.kind.startsWith('ws.'));
  assert.deepEqual(ws.map((e) => [e.kind, e.sock]), [
    ['ws.connect', 's1'], ['ws.open', 's1'], ['ws.connected', 's1'], ['ws.send', 's1'], ['ws.error', 's1'], ['ws.close', 's1'],
    ['ws.connect', 's2'], ['ws.error', 's2']
  ]);
  assert.equal(ws[0].url, 'wss://ws1.chat.zalo.me/?zpw_ver=698&t=1');
  assert.equal(ws[4].stage, 'event');
  assert.equal(ws[5].code, 1006);
  assert.equal(ws[7].stage, 'ctor');
  assert.match(ws[7].error, /SyntaxError: invalid url/);
});

test('websocket hook reports a missing WebSocket', () => {
  const lines = [];
  const win = makeWindow(lines);
  const ctx = vm.createContext(win);
  vm.runInContext(HOOK_SRC, ctx);
  return new Promise((r) => setTimeout(r, 300)).then(() => {
    const ev = events(lines);
    const w = ev.find((e) => e.kind === 'hook.installed' && e.fn === 'websocket');
    assert.equal(w.ok, false);
    assert.equal(w.reason, 'no WebSocket');
    assert.equal(ev.find((e) => e.fn === 'step:websocket').ok, false);
  });
});

// Shapes taken from the 26.11.20 bundle, under made-up module ids.
const BOOT_MODULES = `
  entry: function (module, exports, req) { window.__req = req; },
  'z/wE': function (module, exports) {
    var secret;
    class Z {
      static setDecryptKey(e) { secret = e; }
      static setUIN(e) {}
      static getSecretKey() { return secret; }
      static decodeAES(e, t = 0) { try { if (!secret) throw new Error('no key'); return '{"ok":1}'; } catch (n) { return t < 3 ? this.decodeAES(e, t + 1) : null; } }
      static encodeAES(e, t = 0) { try { if (!secret) throw new Error('no key'); return 'ENC'; } catch (n) { return t < 3 ? this.encodeAES(e, t + 1) : null; } }
    }
    exports.default = Z;
  },
  API2: function (module, exports) {
    class pe {
      static async encryptParam() { return { params: {}, enk: 'k' }; }
      static decryptResp(e, t) { return t; }
      static _request() { return null; }
      static setEndpoints(e, t, n, a, s) { pe.ws = s; }
    }
    exports.default = pe;
  },
  DOMS: function (module, exports) {
    class DomainManager {
      constructor() { this.map = {}; }
      getDomainByType(t) { return this.map[t]; }
      mergeServicesMap_v3(e, t) { Object.assign(this.map, t); }
    }
    exports.a = new DomainManager();
  },
  DBMG: function (module, exports) {
    class DBManager {
      waitForDBMigrate(e, t, s) { return window.__dbFail ? Promise.reject(new Error('migrate failed')) : Promise.resolve(true); }
      cleanupData() {}
    }
    exports.b = DBManager;
  },
  CONT: function (module, exports) {
    class SfMigrate {
      async start(e) { return undefined; }
      async wait() { return new Promise(function () {}); }
      retryStart() {}
      async doStart() {}
    }
    var registry = { sf: new SfMigrate() };
    exports.define = function (n) { return { service: n, token: n }; };
    exports.ModuleContainer = { resolve: function (t) { return registry[t.token || t]; }, resolveToken: function (t) { return registry[t]; }, resolveIfExist: function (t) { return registry[t.token]; } };
  }
`;

test('bootstrap milestones: session.set_key, config.*, db.* begin/end/error, collapsed AES retries', async () => {
  const lines = [];
  const win = makeWindow(lines);
  const ctx = vm.createContext(win);
  vm.runInContext(HOOK_SRC, ctx);
  vm.runInContext(runtimeWith(BOOT_MODULES), ctx);
  await new Promise((r) => setTimeout(r, 5));      // the probe chunk adopts require
  await vm.runInContext(`(async function () {
    var z = __req('z/wE').default;
    var api = __req('API2').default;
    var dm = __req('DOMS').a;
    var Db = __req('DBMG').b;
    var mc = __req('CONT').ModuleContainer;
    z.decodeAES('BEFOREKEY');                       // fails 4 times inside the bundle
    z.encodeAES('{"imei":"x"}');
    var db = new Db();
    await db.waitForDBMigrate({ userId: '1' }, {}, {});
    window.__dbFail = true;
    await db.waitForDBMigrate({ userId: '1' }, {}, {}).catch(function () {});
    var sf = mc.resolve({ token: 'sf' });
    await sf.start({});
    sf.wait();                                      // never settles
    api.setEndpoints(['c'], ['t'], null, { a: 1 }, ['wss://a', 'wss://b']);
    z.setDecryptKey('q83vEjRWeJASNFZ4kBI0Vg==');
    dm.mergeServicesMap_v3({ chat: 'x' }, { chat: ['x'], file: ['y'] });
    z.decodeAES('AFTERKEY');
  })()`, ctx);
  await new Promise((r) => setTimeout(r, 300));
  const ev = events(lines);
  const installed = ev.filter((e) => e.kind === 'hook.installed').map((e) => e.fn);
  for (const fn of ['session-cipher', 'session-key', 'endpoints', 'service-map', 'db:waitForDBMigrate', 'db:sf-migrate', 'api-class']) {
    assert.ok(installed.includes(fn), 'missing hook.installed ' + fn + ' in ' + installed.join(','));
  }
  assert.equal(ev.find((e) => e.fn === 'db:sf-migrate').where, 'di');

  const dec = ev.filter((e) => e.kind === 'session.decode_aes');
  assert.equal(dec.length, 2, 'internal retries are collapsed into one event');
  assert.deepEqual([dec[0].attempts, dec[0].ok, dec[0].plain], [4, false, null]);
  assert.deepEqual([dec[1].attempts, dec[1].ok, dec[1].plain], [1, true, '{"ok":1}']);
  const enc = ev.filter((e) => e.kind === 'session.encode_aes');
  assert.equal(enc.length, 1);
  assert.equal(enc[0].attempts, 4);

  const setKey = ev.filter((e) => e.kind === 'session.set_key');
  assert.equal(setKey.length, 1);
  assert.deepEqual([setKey[0].has_key, setKey[0].key_len, setKey[0].key_bytes], [true, 24, 16]);
  assert.ok(!JSON.stringify(setKey[0]).includes('q83vEjRW'), 'the key itself is never recorded');

  const sm = ev.find((e) => e.kind === 'config.service_map');
  assert.deepEqual([sm.has_new, sm.new_keys, sm.v3_keys], [true, ['chat'], ['chat', 'file']]);
  const epts = ev.find((e) => e.kind === 'config.endpoints');
  assert.equal(epts.ws_count, 2);
  assert.deepEqual(epts.args[2], null);
  assert.deepEqual(epts.args[3], { type: 'object', keys: ['a'] });

  const db = ev.filter((e) => e.kind.startsWith('db.')).map((e) => [e.kind, e.fn, e.call]);
  assert.deepEqual(db, [
    ['db.begin', 'waitForDBMigrate', 1], ['db.end', 'waitForDBMigrate', 1],
    ['db.begin', 'waitForDBMigrate', 2], ['db.error', 'waitForDBMigrate', 2],
    ['db.begin', 'sf.start', 3], ['db.end', 'sf.start', 3],
    ['db.begin', 'sf.wait', 4]
  ], 'sf.wait never settles: no db.end, which is what a stalled bootstrap looks like');
  assert.equal(ev.find((e) => e.kind === 'db.end' && e.call === 1).result, true);
  const err = ev.find((e) => e.kind === 'db.error');
  assert.equal(err.phase, 'reject');
  assert.equal(err.error, 'migrate failed');
  // Order inside authenticate(): db first, then endpoints, key and service map.
  const order = ev.map((e) => e.kind).filter((k) => /^(db\.begin|config\.|session\.set_key)/.test(k));
  assert.deepEqual(order.slice(-3), ['config.endpoints', 'session.set_key', 'config.service_map']);
});

test('keyInfo never includes the key', () => {
  assert.deepEqual(H.keyInfo(null), { has_key: false, key_type: 'null' });
  assert.deepEqual(H.keyInfo('AAAA'), { has_key: true, key_type: 'string', key_len: 4, key_bytes: 3 });
  assert.deepEqual(H.keyInfo('not base64!'), { has_key: true, key_type: 'string', key_len: 11 });
});

// ---------------------------------------- Sync V2 encoder and binary bodies

const ENCODER_MODULES = `
  entry: function (module, exports, req) { window.__req = req; },
  ENCD: function (module, exports) {
    class Zi {
      async initZstdStream() { return 1; }
      async decompress(e) { return new Uint8Array([9, 9, 9]); }
      async deserializeMessage(e) { return { platform: 1, partitionsList: [] }; }
      async deserializeConversation(e) { return { platform: 1, conversationsList: [] }; }
    }
    exports.a = Zi;
  },
  CONT: function (module, exports, req) {
    var Zi = req('ENCD').a;
    var registry = new Map();
    exports.define = function (n) { return { service: n, token: n }; };
    exports.ModuleContainer = { resolve: function (t) { if (!registry.has(t)) registry.set(t, new t()); return registry.get(t); }, resolveToken: function () {}, resolveIfExist: function () {} };
    exports.Zi = Zi;
  }
`;

test('the Sync V2 zstd/protobuf encoder (zi) is found by shape and recorded as di.call sync2-encoder', async () => {
  const lines = [];
  const win = makeWindow(lines);
  const ctx = vm.createContext(win);
  vm.runInContext(HOOK_SRC, ctx);
  vm.runInContext(runtimeWith(ENCODER_MODULES), ctx);
  await new Promise((r) => setTimeout(r, 5));
  await vm.runInContext(`(async function () {
    var c = __req('CONT');
    var enc = c.ModuleContainer.resolve(c.Zi);
    await enc.decompress(new Uint8Array([1, 2]));
    await enc.deserializeMessage(new Uint8Array([3]));
    var other = new c.Zi();                       // made with new: covered through the prototype
    await other.deserializeConversation(new Uint8Array([4]));
  })()`, ctx);
  await new Promise((r) => setTimeout(r, 300));
  const ev = events(lines);
  assert.ok(ev.some((e) => e.kind === 'hook.installed' && e.fn === 'di:sync2-encoder'));
  const calls = ev.filter((e) => e.kind === 'di.call' && e.service === 'sync2-encoder');
  assert.deepEqual(calls.map((e) => e.fn), ['decompress', 'deserializeMessage', 'deserializeConversation']);
  assert.deepEqual(calls[0].args[0], { $b64: 'AQI=', len: 2 });
  assert.deepEqual(calls[0].result, { $b64: 'CQkJ', len: 3 });
  assert.deepEqual(calls[2].result, { platform: 1, conversationsList: [] });
  assert.equal(H.isSyncEncoder({ decompress() {}, deserializeMessage() {} }), false);
});

test('fetch: binary bodies are sent whole as body_bin with timing; media and text are not', async () => {
  const lines = [];
  const win = makeWindow(lines);
  const bodies = {
    'https://transfersync.zaloapp.com/api/TOKEN/download': [200, 'application/octet-stream', Buffer.from([0, 1, 2, 250])],
    'https://s120-ava-talk.zadn.vn/a.jpg': [200, 'image/jpeg', Buffer.from([0xff, 0xd8])],
    'https://wpa.chat.zalo.me/api/x': [200, 'application/json', Buffer.from('{"a":1}')]
  };
  win.fetch = async (url) => {
    const [status, ct, body] = bodies[url];
    return new Response(body, { status, headers: { 'content-type': ct } });
  };
  const ctx = vm.createContext(win);
  vm.runInContext(HOOK_SRC, ctx);
  const sizes = await vm.runInContext(`(async function () {
    var out = [];
    for (var u of ${JSON.stringify(Object.keys(bodies))}) { var r = await fetch(u); out.push((await r.arrayBuffer()).byteLength); }
    return JSON.stringify(out);
  })()`, ctx);
  assert.deepEqual(JSON.parse(sizes), [4, 2, 7], 'the app still reads the full body');
  await new Promise((r) => setTimeout(r, 300));
  const resp = events(lines).filter((e) => e.kind === 'http.response');
  assert.equal(resp.length, 3);
  const bin = resp.find((e) => e.body_bin);
  assert.deepEqual(bin.body_bin, { $b64: Buffer.from([0, 1, 2, 250]).toString('base64'), len: 4 });
  assert.equal(bin.len, 4);
  assert.equal(typeof bin.body_ms, 'number');
  assert.equal(resp.filter((e) => e.body_bin).length, 1);
  assert.ok(resp.some((e) => e.body_text === '{"a":1}'));
});

test('XHR arraybuffer responses become body_bin', async () => {
  const lines = [];
  const win = makeWindow(lines);
  const ctx = vm.createContext(win);
  vm.runInContext(HOOK_SRC, ctx);
  vm.runInContext(`(function () {
    var x = new XMLHttpRequest();
    x.open('GET', 'https://transfersync.zaloapp.com/api/T/download');
    x.responseType = 'arraybuffer';
    x.getResponseHeader = function () { return 'application/octet-stream'; };
    x.send();
    x.response = new Uint8Array([5, 6, 7]).buffer;
    x.finish(200, undefined);
  })()`, ctx);
  await new Promise((r) => setTimeout(r, 300));
  const resp = events(lines).find((e) => e.kind === 'http.response');
  assert.deepEqual(resp.body_bin, { $b64: 'BQYH', len: 3 });
  assert.equal(resp.bytes, undefined);
});
