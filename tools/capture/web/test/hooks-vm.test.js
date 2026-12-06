'use strict';

// The page hooks in a bare vm context (no DOM): webpack discovery for webpack 4
// and webpack 5 shaped runtimes under names the hooks do not know in advance,
// and the shape-based patching of the API class and the session cipher.

const test = require('node:test');
const assert = require('node:assert/strict');
const vm = require('vm');
const { hookSource } = require('../launcher');

function sandbox() {
  const events = [];
  const ctx = vm.createContext({
    setTimeout: unrefTimeout, clearTimeout, btoa, atob,
    __bind: (text) => { for (const l of text.split('\n')) events.push(JSON.parse(l)); }
  });
  vm.runInContext(hookSource({ binding: '__bind', mode: 'raw', statusMs: 600 }), ctx);
  return { ctx, events, run: (code) => vm.runInContext(code, ctx) };
}

// Unref'd timers: the hooks rescan for 20 minutes and must not keep the test alive.
const unrefTimeout = (f, ms) => { const h = setTimeout(f, ms); h.unref(); return h; };
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

const MODULES = `{
  "cipher": function (module) {
    module.exports = { getSecretKey: function () { return 'KEY'; }, encodeAES: function (p) { return 'C(' + p + ')'; }, decodeAES: function (c) { return 'P(' + c + ')'; } };
  },
  "api": function (module, exports) {
    function Api() {}
    Api.encryptParam = function (params, name) { return Promise.resolve({ params: { params: 'EP' }, enk: 'ENK' }); };
    Api.decryptResp = function (enk, p) { return p.then(function (r) { return { data: { ok: r.data.data } }; }); };
    Api._request = function (isGet, target, data, config, cmdId) { return 'sent'; };
    exports.default = Api;
  },
  "entry": function (module, exports, req) {
    var c = req("cipher"), Api = req("api").default;
    globalThis.results = [c.encodeAES('hi'), c.decodeAES('xyz'), Api._request(false, 'https://h/api/x?zpw_type=30', 'params=1', {}, 42)];
    Api.encryptParam({ imei: 'I' }, 'getlogininfo');
    Api.decryptResp('ENK', Promise.resolve({ status: 200, data: { data: 'CT' } }));
  }
}`;

// webpack 4 jsonp runtime (the shape of webpack/lib/web/JsonpMainTemplatePlugin).
const WEBPACK4_RUNTIME = `(function () {
  var modules = {}, cache = {}, deferred = [], installed = { rt: 0 };
  function req(id) { if (cache[id]) return cache[id].exports; var m = cache[id] = { i: id, l: false, exports: {} }; modules[id].call(m.exports, m, m.exports, req); m.l = true; return m.exports; }
  req.m = modules; req.c = cache;
  function cb(data) {
    var ids = data[0], more = data[1], exec = data[2];
    for (var i = 0; i < ids.length; i++) installed[ids[i]] = 0;
    for (var k in more) if (Object.prototype.hasOwnProperty.call(more, k)) modules[k] = more[k];
    if (parent) parent(data);
    deferred.push.apply(deferred, exec || []);
    while (deferred.length) { var d = deferred.shift(); req(d[0]); }
  }
  var arr = globalThis["webpackJsonpzalo_v4"] = globalThis["webpackJsonpzalo_v4"] || [];
  var old = arr.push.bind(arr);
  arr.push = cb;
  arr = arr.slice();
  for (var i = 0; i < arr.length; i++) cb(arr[i]);
  var parent = old;
})();`;

const WEBPACK5_RUNTIME = `(function () {
  var modules = {}, cache = {}, installed = {};
  function req(id) { if (cache[id]) return cache[id].exports; var m = cache[id] = { id: id, loaded: false, exports: {} }; modules[id].call(m.exports, m, m.exports, req); m.loaded = true; return m.exports; }
  req.m = modules; req.c = cache;
  function webpackJsonpCallback(parentPush, data) {
    var ids = data[0], more = data[1], runtime = data[2];
    if (ids.some(function (id) { return installed[id] !== 0; })) {
      for (var k in more) if (Object.prototype.hasOwnProperty.call(more, k)) modules[k] = more[k];
      if (runtime) runtime(req);
    }
    if (parentPush) parentPush(data);
    ids.forEach(function (id) { installed[id] = 0; });
  }
  var g = globalThis.webpackChunkzalo_v5 = globalThis.webpackChunkzalo_v5 || [];
  g.forEach(webpackJsonpCallback.bind(null, 0));
  g.push = webpackJsonpCallback.bind(null, g.push.bind(g));
})();`;

function checkPatched(t, s) {
  const kinds = s.events.map((e) => e.kind);
  const fns = s.events.filter((e) => e.kind === 'hook.installed').map((e) => e.fn);
  for (const fn of ['base', 'webpack-global', 'webpack-require', 'session-cipher', 'api-class']) assert.ok(fns.includes(fn), `${fn} installed (got ${fns})`);
  assert.deepEqual(JSON.parse(JSON.stringify(s.run('results'))), ['C(hi)', 'P(xyz)', 'sent']);
  const enc = s.events.find((e) => e.kind === 'session.encode_aes');
  assert.deepEqual([enc.plain, enc.cipher, enc.key, enc.via], ['hi', 'C(hi)', 'KEY', 'hook']);
  const dec = s.events.find((e) => e.kind === 'session.decode_aes');
  assert.deepEqual([dec.cipher, dec.plain], ['xyz', 'P(xyz)']);
  const req = s.events.find((e) => e.kind === 'api.request');
  assert.equal(req.cmd_id, 42);
  const ep = s.events.find((e) => e.kind === 'api.encrypt_param');
  assert.deepEqual([ep.api_name, ep.plain, ep.sent, ep.enk], ['getlogininfo', { imei: 'I' }, { params: 'EP' }, 'ENK']);
  const dr = s.events.find((e) => e.kind === 'api.decrypt_resp');
  assert.deepEqual([dr.cipher, dr.plain, dr.status], ['CT', { ok: 'CT' }, 200]);
  assert.ok(kinds.includes('hook.status'), 'hook.status after statusMs');
  const status = s.events.find((e) => e.kind === 'hook.status');
  assert.deepEqual(status.shapes.sort(), ['api-class', 'session-cipher']);
}

test('binding is required, and is removed from the global object', () => {
  const ctx = vm.createContext({ setTimeout: unrefTimeout });
  vm.runInContext(hookSource({ binding: '__nope', mode: 'raw' }), ctx);
  assert.equal(vm.runInContext('typeof WebAssembly.instantiate.__zalorHooked', ctx), 'undefined');
  const s = sandbox();
  assert.equal(s.run('typeof __bind'), 'undefined');
});

test('webpack 4: chunk queued before the runtime, unknown jsonp name', async (t) => {
  const s = sandbox();
  s.run(`(globalThis.webpackJsonpzalo_v4 = globalThis.webpackJsonpzalo_v4 || []).push([["main"], ${MODULES}, [["entry"]]]);`);
  await wait(400); // the hooks' scan timer finds the array and traps push
  s.run(WEBPACK4_RUNTIME);
  await wait(700);
  checkPatched(t, s);
  assert.equal(s.events.find((e) => e.fn === 'webpack-global').live, false);
});

test('webpack 5: live runtime found by scan, then a chunk with a runtime callback', async (t) => {
  const s = sandbox();
  s.run(WEBPACK5_RUNTIME);
  await wait(400);
  s.run(`(globalThis.webpackChunkzalo_v5 = globalThis.webpackChunkzalo_v5 || []).push([["main"], ${MODULES}, function (req) { req("entry"); }]);`);
  await wait(700);
  checkPatched(t, s);
  const g = s.events.find((e) => e.fn === 'webpack-global');
  assert.deepEqual([g.live, g.v5], [true, true]);
});

test('webpack 5: modules that ran before discovery are found through the module cache', async (t) => {
  const s = sandbox();
  s.run(WEBPACK5_RUNTIME);
  // Chunk pushed in the same script as the runtime: no chance to wrap factories.
  s.run(`globalThis.webpackChunkzalo_v5.push([["main"], ${MODULES.replace(/"entry"[\s\S]*$/, '"entry": function () {} }')}, function (req) { req("cipher"); req("api"); }]);`);
  await wait(400);
  const fns = s.events.filter((e) => e.kind === 'hook.installed').map((e) => e.fn);
  assert.ok(fns.includes('session-cipher') && fns.includes('api-class'), String(fns));
});

test('the Sync V2 encoder (zi) is found by shape, through the DI container and as a class', async () => {
  const s = sandbox();
  s.run(WEBPACK5_RUNTIME);
  await wait(400);
  s.run(`(globalThis.webpackChunkzalo_v5 = globalThis.webpackChunkzalo_v5 || []).push([["sync"], {
    "enc": function (module, exports) {
      class Zi {
        async decompress(e) { return new Uint8Array([1, 2]); }
        async deserializeMessage(e) { return { partitionsList: [] }; }
        async deserializeConversation(e) { return { conversationsList: [] }; }
      }
      exports.a = Zi;
    },
    "di": function (module, exports, req) {
      var reg = new Map();
      exports.define = function (n) { return { token: n }; };
      exports.ModuleContainer = { resolve: function (t) { if (!reg.has(t)) reg.set(t, new t()); return reg.get(t); }, resolveToken: function () {}, resolveIfExist: function () {} };
    },
    "run": function (module, exports, req) {
      var Zi = req("enc").a, mc = req("di").ModuleContainer;
      globalThis.p = mc.resolve(Zi).decompress(new Uint8Array([7])).then(function () { return new Zi().deserializeMessage(new Uint8Array([8])); });
    }
  }, function (req) { req("run"); }]);`);
  await s.run('p');
  await wait(300);
  const calls = s.events.filter((e) => e.kind === 'di.call' && e.service === 'sync2-encoder');
  assert.deepEqual(calls.map((e) => e.fn), ['decompress', 'deserializeMessage']);
  assert.deepEqual(calls[0].result, { $b64: 'AQI=', len: 2 });
});
