/*
 * zalor web capture: crypto-boundary hooks for Zalo Web (chat.zalo.me).
 *
 * A modified copy of ../../hooks/zalor-capture.js (the desktop hooks). The web
 * launcher (../launcher.js) injects it:
 *   - into every page and iframe with Page.addScriptToEvaluateOnNewDocument,
 *     before any page script runs;
 *   - into dedicated, shared and service workers with Runtime.evaluate while the
 *     worker is paused by Target.setAutoAttach({waitForDebuggerOnStart}).
 * The launcher wraps this file as `(function(){ var __zalorWebCfg = {...}; <this> })()`.
 *
 * Differences from the desktop hooks:
 *   - Sink: a CDP binding (Runtime.addBinding, name in __zalorWebCfg.binding)
 *     instead of the Electron preload's __zalorCaptureSink. The binding is
 *     deleted from the global object once captured. Redaction, seq numbers and
 *     files are done by the launcher.
 *   - No XMLHttpRequest, fetch or WebSocket wrappers: the launcher records the
 *     wire through the CDP Network domain, for pages and workers, and links the
 *     plaintext events below to requests itself (plain_seq, encrypt_param_seq,
 *     response_id).
 *   - Webpack discovery does not assume `window.webpackJsonp`: any global named
 *     webpackJsonp* / webpackChunk* is found by scanning after each script load
 *     (and on a timer, and after importScripts in workers), and both webpack 4
 *     (executeModules) and webpack 5 (runtime callback) probes are supported.
 *     Targets are still found by the shape of their exports.
 *   - SubtleCrypto events also carry `decoded_text` for AES outputs that are
 *     text, and `inflated` {codec, decoded_text} for outputs that look like
 *     zlib/gzip (the websocket payload after AES-GCM, encrypt=2).
 *   - wasm.instantiate is reported for every module (exports listed only for
 *     zproto* modules; only zproto* exports are wrapped).
 *   - Worker RPC (worker.call/worker.result) is recorded for every dedicated
 *     worker whose messages look like workerpool's {id, method, params}; there
 *     is no `#zalor-capture` URL marker and no postMessage forwarding.
 *   - Event fields never use `source` (the launcher sets source:"web"); hook
 *     records carry via:"hook". login.step from key_sync calls has
 *     step_source:"key_sync".
 *
 * It never opens a connection.
 */
(function (root, cfg) {
  'use strict';

  if (!cfg || typeof cfg.binding !== 'string') return;
  var MARK = typeof Symbol === 'function' ? Symbol.for('zalor.web.capture') : '__zalorWebCaptureActive';
  if (root[MARK]) return;
  var bind = root[cfg.binding];
  if (typeof bind !== 'function') return;
  try { Object.defineProperty(root, MARK, { value: true }); } catch (_) { return; }
  try { delete root[cfg.binding]; } catch (_) { /* keep it */ }

  var VERSION = 1;
  var MAX_TEXT = 4 * 1024 * 1024;
  var MAX_BYTES = 1024 * 1024;
  var MAX_WASM_ARG = 4 * 1024 * 1024;
  var FLUSH_MS = 30;
  var DI_TARGETS = { 'sync2-proto': 1, 'key_sync': 1, 'trust-protocol': 1, 'linking-trust-service': 1 };
  // The Sync V2 zstd + protobuf singleton (`zi` in the 26.11.20 shared-worker
  // bundle, resolved as `ModuleContainer.resolve(zi)` by the conversation and
  // message builders; sync-v2-flow.md §3, §6). Its token is a class, not a
  // string, so it is found by shape. Recorded as di.call service `sync2-encoder`.
  var ENCODER_SERVICE = 'sync2-encoder';
  function isSyncEncoder(o) {
    try {
      return !!o && (typeof o === 'object' || typeof o === 'function') && typeof o.decompress === 'function' &&
        typeof o.deserializeMessage === 'function' && typeof o.deserializeConversation === 'function';
    } catch (_) { return false; }
  }
  // A module export (or one of its named exports) that is the encoder class:
  // its prototype is wrapped, so instances made with `new` are covered too.
  // Returns true when something was hooked.
  function findSyncEncoder(ex, hook) {
    if (!ex || (typeof ex !== 'object' && typeof ex !== 'function')) return false;
    var cands = [ex];
    try {
      var keys = Object.keys(ex);
      for (var i = 0; i < keys.length && i < 200; i++) {
        var v;
        try { v = ex[keys[i]]; } catch (_) { continue; }
        if (typeof v === 'function' || (v && typeof v === 'object')) cands.push(v);
      }
    } catch (_) { /* exotic export */ }
    var hit = false;
    for (var j = 0; j < cands.length; j++) {
      var c = cands[j];
      var target = null;
      try {
        if (typeof c === 'function' && c.prototype && isSyncEncoder(c.prototype)) target = c.prototype;
        else if (c && typeof c === 'object' && isSyncEncoder(c)) target = c;
      } catch (_) { target = null; }
      if (target && !target.__zalorHooked) { hook(target); hit = true; }
    }
    return hit;
  }
  var WEBPACK_GLOBAL = /^webpack(?:Jsonp|Chunk)/;

  // ---------------------------------------------------------------- encoding

  function now() {
    try { return root.performance.timeOrigin + root.performance.now(); } catch (_) { return Date.now(); }
  }

  function b64(u8) {
    var out = '';
    for (var i = 0; i < u8.length; i += 0x8000) {
      out += String.fromCharCode.apply(null, u8.subarray(i, Math.min(i + 0x8000, u8.length)));
    }
    return root.btoa(out);
  }

  function hex(u8) {
    var s = '';
    for (var i = 0; i < u8.length; i++) s += (u8[i] < 16 ? '0' : '') + u8[i].toString(16);
    return s;
  }

  function asBytes(v) {
    if (!v) return null;
    if (v instanceof Uint8Array) return v;
    if (v instanceof ArrayBuffer) return new Uint8Array(v);
    if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
    // Cross-realm buffers (iframes, workers) fail instanceof.
    var tag = Object.prototype.toString.call(v);
    if (tag === '[object ArrayBuffer]') return new Uint8Array(v);
    if (/^\[object (?:Uint8|Int8|Uint8Clamped|Uint16|Int16|Uint32|Int32|Float32|Float64|BigInt64|BigUint64)Array\]$/.test(tag) || tag === '[object DataView]') {
      return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
    }
    return null;
  }

  function bytesField(u8, cap) {
    var limit = cap || MAX_BYTES;
    var cut = u8.length > limit;
    var out = { $b64: b64(cut ? u8.subarray(0, limit) : u8), len: u8.length };
    if (cut) out.truncated = true;
    return out;
  }

  // JSON-safe deep copy taken at call time. Bytes become {$b64,len}, BigInt
  // becomes {$bigint}.
  function safe(value, depth, seen) {
    depth = depth || 0;
    if (value === null || value === undefined) return value === undefined ? null : value;
    var t = typeof value;
    if (t === 'string') return value.length > MAX_TEXT ? value.slice(0, MAX_TEXT) + '...[truncated]' : value;
    if (t === 'number') return isFinite(value) ? value : String(value);
    if (t === 'boolean') return value;
    if (t === 'bigint') return { $bigint: value.toString() };
    if (t === 'function') return '[function ' + (value.name || 'anonymous') + ']';
    if (t === 'symbol') return String(value);
    var bytes = asBytes(value);
    if (bytes) return bytesField(bytes);
    if (depth > 12) return '[depth]';
    seen = seen || [];
    if (seen.indexOf(value) >= 0) return '[cycle]';
    seen.push(value);
    try {
      if (value instanceof Error || Object.prototype.toString.call(value) === '[object Error]') {
        return { $error: String(value.name || 'Error'), message: String(value.message || '') };
      }
      if (Array.isArray(value)) {
        var arr = [];
        for (var i = 0; i < value.length && i < 10000; i++) arr.push(safe(value[i], depth + 1, seen));
        return arr;
      }
      if (value instanceof Map) {
        var m = [];
        value.forEach(function (v, k) { m.push([safe(k, depth + 1, seen), safe(v, depth + 1, seen)]); });
        return { $map: m };
      }
      if (value instanceof Set) {
        var st = [];
        value.forEach(function (v) { st.push(safe(v, depth + 1, seen)); });
        return { $set: st };
      }
      if (value instanceof Promise) return '[promise]';
      var out = {};
      var keys = Object.keys(value);
      for (var j = 0; j < keys.length && j < 2000; j++) {
        var k = keys[j];
        var v;
        try { v = value[k]; } catch (_) { v = '[getter threw]'; }
        out[k] = safe(v, depth + 1, seen);
      }
      // wasm-bindgen wrapper objects keep their data behind prototype getters.
      var bindgenOnly = keys.every(function (key) { return key === '__wbg_ptr' || key === 'ptr'; });
      if (bindgenOnly && value.constructor && value.constructor !== Object) {
        out.$class = String(value.constructor.name || '');
        var proto = Object.getPrototypeOf(value);
        Object.getOwnPropertyNames(proto || {}).forEach(function (name) {
          var d = Object.getOwnPropertyDescriptor(proto, name);
          if (d && d.get && name !== '__proto__') {
            try { out[name] = safe(value[name], depth + 1, seen); } catch (_) { /* freed */ }
          }
        });
      }
      return out;
    } finally {
      seen.pop();
    }
  }

  function utf8Decode(u8) {
    try { return new TextDecoder('utf-8', { fatal: true }).decode(u8); } catch (_) { return null; }
  }

  function splitQuery(qs) {
    if (!qs) return [];
    return qs.split('&').filter(Boolean).map(function (part) {
      var eq = part.indexOf('=');
      var k = eq < 0 ? part : part.slice(0, eq);
      var v = eq < 0 ? null : part.slice(eq + 1);
      function dec(s) { try { return decodeURIComponent(s); } catch (_) { return s; } }
      return [dec(k), v === null ? null : dec(v)];
    });
  }

  function describeBody(body) {
    if (body === undefined || body === null) return null;
    if (typeof body === 'string') {
      var out = { type: 'text', len: body.length, body_text: body.length > MAX_TEXT ? body.slice(0, MAX_TEXT) : body };
      if (/^[^=&\s]+=[^&]*(?:&[^=&\s]+=[^&]*)*$/.test(body.slice(0, 4096))) out.form = splitQuery(body);
      return out;
    }
    var bytes = asBytes(body);
    if (bytes) return { type: 'bytes', len: bytes.length, bytes: bytesField(bytes, 256 * 1024) };
    return { type: typeof body };
  }

  // ------------------------------------------------------------------ capture

  function createCapture(writeLines) {
    var seq = 0;
    var queue = [];
    var timer = null;

    function flush() {
      timer = null;
      if (!queue.length) return;
      var batch = queue.join('\n');
      queue = [];
      try { writeLines(batch); } catch (_) { /* binding gone */ }
    }

    function emit(kind, fields, t) {
      var ev = { v: VERSION, t: t || now(), seq: ++seq, kind: kind, via: 'hook' };
      if (fields) for (var k in fields) if (Object.prototype.hasOwnProperty.call(fields, k)) ev[k] = fields[k];
      var line;
      try { line = JSON.stringify(ev); } catch (e) {
        line = JSON.stringify({ v: VERSION, t: ev.t, seq: ev.seq, kind: 'capture.error', via: 'hook', where: 'serialize:' + kind, error: String(e.message) });
      }
      queue.push(line);
      if (queue.length >= 200) flush();
      else if (!timer) timer = setTimeout(flush, FLUSH_MS);
      return ev.seq;
    }

    function error(where, e) {
      emit('capture.error', { where: where, error: String((e && (e.stack || e.message)) || e).slice(0, 2000) });
    }

    return { emit: emit, error: error, flush: flush };
  }

  // ------------------------------------------------------------- SubtleCrypto

  function inflate(u8, format) {
    var DS = root.DecompressionStream;
    if (!DS) return Promise.reject(new Error('no DecompressionStream'));
    var stream = new Blob([u8]).stream().pipeThrough(new DS(format));
    return new Response(stream).arrayBuffer().then(function (ab) { return new Uint8Array(ab); });
  }

  function inflateAny(u8) {
    var gz = u8.length >= 2 && u8[0] === 0x1f && u8[1] === 0x8b;
    var formats = gz ? ['gzip', 'deflate', 'deflate-raw'] : ['deflate', 'deflate-raw', 'gzip'];
    var i = 0;
    function next(lastErr) {
      if (i >= formats.length) return Promise.reject(lastErr || new Error('inflate failed'));
      var f = formats[i++];
      return inflate(u8, f).then(function (out) { return { codec: f, bytes: out }; }, next);
    }
    return next(null);
  }

  function looksCompressed(u8) {
    if (u8.length < 2) return false;
    if (u8[0] === 0x1f && u8[1] === 0x8b) return true;
    return (u8[0] & 0x0f) === 8 && ((u8[0] << 8) | u8[1]) % 31 === 0;
  }

  function looksText(s) { return typeof s === 'string' && /^\s*[[{"]/.test(s); }

  function hookSubtle(cap) {
    var SC = root.SubtleCrypto;
    if (!SC || !SC.prototype || SC.prototype.__zalorHooked) return false;
    var P = SC.prototype;
    var oDecrypt = P.decrypt;
    var oEncrypt = P.encrypt;
    var oImport = P.importKey;
    Object.defineProperty(P, '__zalorHooked', { value: true });

    function algFields(alg) {
      var a = typeof alg === 'string' ? { name: alg } : (alg || {});
      var f = { alg: String(a.name || '') };
      var iv = asBytes(a.iv || a.counter);
      if (iv) f.iv_hex = hex(iv);
      var aad = asBytes(a.additionalData);
      if (aad) f.aad_hex = hex(aad);
      if (a.tagLength) f.tag_length = a.tagLength;
      return f;
    }

    function wrapCipher(orig, kind) {
      return function (alg, key, data) {
        var p = orig.apply(this, arguments);
        try {
          var f = algFields(alg);
          if (/^AES-/i.test(f.alg)) {
            var input = asBytes(data);
            f.input = input ? bytesField(input.slice()) : null;
            var t = now();
            p.then(function (out) {
              var u8 = asBytes(out);
              f.output = u8 ? bytesField(u8) : null;
              if (!u8) { cap.emit(kind, f, t); return; }
              var txt = utf8Decode(u8);
              if (looksText(txt)) f.decoded_text = txt;
              if (kind === 'webcrypto.decrypt' && looksCompressed(u8)) {
                inflateAny(u8).then(function (r) {
                  f.inflated = { codec: r.codec, decoded_text: utf8Decode(r.bytes) };
                  cap.emit(kind, f, t);
                }, function (e) {
                  f.inflated = { error: String((e && e.message) || e) };
                  cap.emit(kind, f, t);
                });
              } else {
                cap.emit(kind, f, t);
              }
            }, function (e) { f.error = String((e && e.message) || e); cap.emit(kind, f, t); });
          }
        } catch (e) { cap.error(kind, e); }
        return p;
      };
    }

    P.decrypt = wrapCipher(oDecrypt, 'webcrypto.decrypt');
    P.encrypt = wrapCipher(oEncrypt, 'webcrypto.encrypt');
    P.importKey = function (format, keyData, alg) {
      var p = oImport.apply(this, arguments);
      try {
        var f = algFields(alg);
        if (format === 'raw' && /^AES-/i.test(f.alg)) {
          var u8 = asBytes(keyData);
          f.format = format;
          f.key_data = u8 ? bytesField(u8.slice()) : null;
          cap.emit('webcrypto.import_key', f);
        }
      } catch (e) { cap.error('webcrypto.import_key', e); }
      return p;
    };
    return true;
  }

  // ------------------------------------------------------------- wasm (raw)

  function guessWasmModule(url, names) {
    if (url) {
      var m = /([A-Za-z0-9_]+?)_bg[.\w]*\.wasm/.exec(url);
      if (m) return m[1];
      var m2 = /([A-Za-z0-9_-]+)(?:\.[0-9a-f]{6,})?\.wasm/.exec(url);
      if (m2) return m2[1];
    }
    var all = names.join(' ');
    if (/zprotoTrust/.test(all)) return 'trusted_device_protocol';
    if (/zprotoSync2/.test(all)) return 'libzproto_wasm';
    if (/[Bb]ackup/.test(all)) return 'libzproto_backup_wasm';
    return 'unknown';
  }

  function wrapWasmExports(cap, ex, modName) {
    var names = Object.keys(ex);
    var out = {};
    var state = { sp: null };
    names.forEach(function (n) {
      var v = ex[n];
      if (typeof v !== 'function') { out[n] = v; return; }
      if (n === '__wbindgen_add_to_stack_pointer') {
        out[n] = function (d) { var r = v(d); if (d < 0) state.sp = r; return r; };
        return;
      }
      if (!/zproto/i.test(n) || /_free$/.test(n)) { out[n] = v; return; }
      out[n] = function () {
        var args = Array.prototype.slice.call(arguments);
        var mem = ex.memory;
        var size = mem ? mem.buffer.byteLength : 0;
        var retptr = (args.length && typeof args[0] === 'number' && state.sp !== null && args[0] === state.sp) ? args[0] : null;
        var ins = [];
        var i = retptr !== null ? 1 : 0;
        while (mem && i + 1 < args.length) {
          var a = args[i];
          var b = args[i + 1];
          if (typeof a === 'number' && typeof b === 'number' && a > 0 && b >= 0 && b <= MAX_WASM_ARG && a + b <= size) {
            ins.push({ arg: i, ptr: a, len: b, bytes: bytesField(new Uint8Array(mem.buffer, a, b).slice()) });
            i += 2;
          } else {
            i += 1;
          }
        }
        var t0 = now();
        var ret;
        var err = null;
        try { ret = v.apply(this, args); } catch (e) { err = e; }
        var rec = { module: modName, export: n, argv: args.map(function (x) { return typeof x === 'bigint' ? { $bigint: x.toString() } : x; }), in: ins, ms: Math.round((now() - t0) * 1000) / 1000 };
        if (ret !== undefined) rec.ret = typeof ret === 'bigint' ? { $bigint: ret.toString() } : ret;
        if (retptr !== null && mem) {
          try {
            var dv = new DataView(mem.buffer);
            var w = [dv.getInt32(retptr, true), dv.getInt32(retptr + 4, true), dv.getInt32(retptr + 8, true), dv.getInt32(retptr + 12, true)];
            rec.retptr = { words: w };
            if (w[0] > 0 && w[1] >= 0 && w[1] <= MAX_WASM_ARG && w[0] + w[1] <= mem.buffer.byteLength) {
              rec.retptr.bytes = bytesField(new Uint8Array(mem.buffer, w[0], w[1]).slice());
            }
          } catch (_) { /* ignore */ }
        }
        if (err) rec.error = String((err && err.message) || err);
        cap.emit('wasm.call', rec, t0);
        if (err) throw err;
        return ret;
      };
    });
    return out;
  }

  function hookWasm(cap) {
    var WA = root.WebAssembly;
    if (!WA || WA.__zalorHooked) return false;
    Object.defineProperty(WA, '__zalorHooked', { value: true });
    var oInst = WA.instantiate;
    var oStream = WA.instantiateStreaming;

    function wrapResult(res, url) {
      try {
        var inst = res instanceof WA.Instance ? res : res && res.instance;
        if (!inst) return res;
        var names = Object.keys(inst.exports);
        var zp = names.filter(function (n) { return /zproto/.test(n); });
        var modName = guessWasmModule(url, names);
        cap.emit('wasm.instantiate', { module: modName, url: url || null, export_count: names.length, exports: zp });
        if (!zp.length) return res;
        var proxy = Object.create(WA.Instance.prototype, { exports: { value: wrapWasmExports(cap, inst.exports, modName), enumerable: true } });
        return res instanceof WA.Instance ? proxy : { instance: proxy, module: res.module };
      } catch (e) {
        cap.error('wasm.wrap', e);
        return res;
      }
    }

    WA.instantiate = function () {
      var p = oInst.apply(this, arguments);
      return p.then(function (res) { return wrapResult(res, null); });
    };
    if (typeof oStream === 'function') {
      WA.instantiateStreaming = function (src) {
        var urlP = Promise.resolve(src).then(function (r) { return (r && r.url) || null; }, function () { return null; });
        var p = oStream.apply(this, arguments);
        return Promise.all([p, urlP]).then(function (a) { return wrapResult(a[0], a[1]); });
      };
    }
    return true;
  }

  // ------------------------------------------------- dedicated worker RPC

  function hookWorker(cap) {
    var W = root.Worker;
    if (!W || W.__zalorHooked) return false;
    var nextWid = 0;
    var Z = function (url, opts) {
      var w = opts === undefined ? new W(url) : new W(url, opts);
      var wid = 'w' + (++nextWid);
      var pending = {};
      try {
        cap.emit('worker.create', { wid: wid, url: String(url), name: opts && opts.name ? String(opts.name) : null });
        w.addEventListener('message', function (ev) {
          var d = ev.data;
          if (!d || typeof d !== 'object' || d.id === undefined || d.isEvent) return;
          var call = pending[d.id];
          if (!call) return;
          delete pending[d.id];
          var f = { wid: wid, rpc_id: d.id, method: call.method, ms: Math.round(now() - call.t0) };
          if (d.error) f.error = safe(d.error); else f.result = safe(d.result);
          cap.emit('worker.result', f);
        });
        var oPost = w.postMessage;
        w.postMessage = function (msg) {
          try {
            if (msg && typeof msg === 'object' && typeof msg.method === 'string' && msg.id !== undefined) {
              pending[msg.id] = { method: msg.method, t0: now() };
              cap.emit('worker.call', { wid: wid, rpc_id: msg.id, method: msg.method, params: safe(msg.params) });
            }
          } catch (e) { cap.error('worker.post', e); }
          return oPost.apply(w, arguments);
        };
      } catch (e) { cap.error('worker.ctor', e); }
      return w;
    };
    Z.prototype = W.prototype;
    Object.defineProperty(Z, '__zalorHooked', { value: true });
    root.Worker = Z;
    return true;
  }

  // ------------------------------------------------------- webpack modules

  function isFn(f) { return typeof f === 'function'; }

  function wrapMethod(obj, name, factory) {
    var orig = obj[name];
    if (!isFn(orig) || orig.__zalorHooked) return false;
    var w = factory(orig);
    w.__zalorHooked = true;
    try { obj[name] = w; } catch (_) { return false; }
    return obj[name] === w;
  }

  function promiseLike(p) { return p && typeof p.then === 'function'; }

  // API class: pre-login ParamCipher requests (encryptParam/decryptResp) and
  // the commandId of every request.
  function patchApiClass(cap, api) {
    wrapMethod(api, 'encryptParam', function (orig) {
      return function (params, apiName) {
        var plain = safe(params);
        var t = now();
        var p = orig.apply(this, arguments);
        if (promiseLike(p)) {
          p.then(function (r) {
            cap.emit('api.encrypt_param', { api_name: apiName === undefined ? null : apiName, plain: plain, sent: safe(r && r.params), enk: r ? r.enk : null }, t);
          }, function (e) { cap.emit('api.encrypt_param', { api_name: apiName, plain: plain, error: safe(e) }, t); });
        }
        return p;
      };
    });
    wrapMethod(api, 'decryptResp', function (orig) {
      return function (enk, respPromise) {
        if (!enk || !promiseLike(respPromise)) return orig.apply(this, arguments);
        var rec = { enk: enk };
        var t = now();
        var tapped = respPromise.then(function (r) {
          try { rec.status = r && r.status; rec.envelope = safe(r && r.data); } catch (_) { /* ignore */ }
          return r;
        });
        var args = Array.prototype.slice.call(arguments);
        args[1] = tapped;
        var out = orig.apply(this, args);
        if (promiseLike(out)) {
          out.then(function (r) {
            rec.plain = safe(r && r.data);
            var cipher = rec.envelope && rec.envelope.data;
            if (typeof cipher === 'string') rec.cipher = cipher;
            cap.emit('api.decrypt_resp', rec, t);
          }, function (e) {
            rec.error = safe(e && (e.data || e.message || e));
            cap.emit('api.decrypt_resp', rec, t);
          });
        }
        return out;
      };
    });
    wrapMethod(api, '_request', function (orig) {
      return function (isGet, target, data, config, cmdId, subCmdId) {
        try {
          var f = { method: isGet ? 'GET' : 'POST', cmd_id: cmdId === undefined ? null : cmdId, sub_cmd_id: subCmdId === undefined ? null : subCmdId };
          if (typeof target === 'string') f.url = target;
          else if (target && typeof target === 'object') f.endpoint = { domain_type: target.domainType, path: target.path, query: target.query ? splitQuery(String(target.query)) : null };
          if (typeof data === 'string') f.body = describeBody(data);
          cap.emit('api.request', f);
        } catch (e) { cap.error('api.request', e); }
        return orig.apply(this, arguments);
      };
    });
    cap.emit('hook.installed', { fn: 'api-class' });
  }

  // Session cipher (AES-CBC, key = base64(zpw_enk), zero IV).
  function patchSessionCipher(cap, z) {
    function key(self) {
      try { return self.getSecretKey(); } catch (_) { return null; }
    }
    wrapMethod(z, 'encodeAES', function (orig) {
      return function (plain) {
        var r = orig.apply(this, arguments);
        try { cap.emit('session.encode_aes', { plain: typeof plain === 'string' ? plain : safe(plain), cipher: r, key: key(this) }); } catch (e) { cap.error('session.encode_aes', e); }
        return r;
      };
    });
    wrapMethod(z, 'decodeAES', function (orig) {
      return function (cipher) {
        var r = orig.apply(this, arguments);
        try { cap.emit('session.decode_aes', { cipher: cipher, plain: r, key: key(this) }); } catch (e) { cap.error('session.decode_aes', e); }
        return r;
      };
    });
    cap.emit('hook.installed', { fn: 'session-cipher' });
  }

  function patchInstance(cap, inst, service) {
    if (!inst || typeof inst !== 'object' || inst.__zalorHooked) return;
    try { Object.defineProperty(inst, '__zalorHooked', { value: true }); } catch (_) { return; }
    var names = {};
    var o = inst;
    while (o && o !== Object.prototype) {
      Object.getOwnPropertyNames(o).forEach(function (n) {
        if (n === 'constructor' || names[n]) return;
        var d = Object.getOwnPropertyDescriptor(o, n);
        if (d && isFn(d.value)) names[n] = true;
      });
      o = Object.getPrototypeOf(o);
    }
    var nextCall = 0;
    Object.keys(names).forEach(function (n) {
      wrapMethod(inst, n, function (orig) {
        return function () {
          var id = ++nextCall;
          var t0 = now();
          var args = safe(Array.prototype.slice.call(arguments));
          if (service === 'key_sync') cap.emit('login.step', { step_source: 'key_sync', step: n });
          var r;
          try { r = orig.apply(this, arguments); } catch (e) {
            cap.emit('di.call', { service: service, fn: n, id: id, args: args, error: safe(e) }, t0);
            throw e;
          }
          if (promiseLike(r)) {
            r.then(function (v) { cap.emit('di.call', { service: service, fn: n, id: id, args: args, result: safe(v), ms: Math.round(now() - t0) }, t0); },
              function (e) { cap.emit('di.call', { service: service, fn: n, id: id, args: args, error: safe(e), ms: Math.round(now() - t0) }, t0); });
          } else {
            cap.emit('di.call', { service: service, fn: n, id: id, args: args, result: safe(r) }, t0);
          }
          return r;
        };
      });
    });
    cap.emit('hook.installed', { fn: 'di:' + service, methods: Object.keys(names) });
  }

  function patchContainer(cap, mc) {
    function tokenOf(x) { return typeof x === 'string' ? x : (x && typeof x.token === 'string' ? x.token : null); }
    ['resolve', 'resolveToken', 'resolveIfExist'].forEach(function (name) {
      wrapMethod(mc, name, function (orig) {
        return function (tok) {
          var r = orig.apply(this, arguments);
          try {
            var t = tokenOf(tok);
            if (t && DI_TARGETS[t] && r && !r.__zalorHooked) patchInstance(cap, r, t);
            else if (r && typeof r === 'object' && !r.__zalorHooked && isSyncEncoder(r)) patchInstance(cap, r, ENCODER_SERVICE);
          } catch (e) { cap.error('di.resolve', e); }
          return r;
        };
      });
    });
    cap.emit('hook.installed', { fn: 'di-container' });
  }

  function createWebpackHooks(cap) {
    var st = { reqs: [], arrays: [], done: new WeakSet(), shapes: {} };

    function seen(obj) {
      if (st.done.has(obj)) return true;
      st.done.add(obj);
      return false;
    }

    function onModule(id, module) {
      var ex = module && module.exports;
      if (!ex || (typeof ex !== 'object' && typeof ex !== 'function')) return;
      var cands = [ex];
      try { if (ex.default && ex.default !== ex) cands.push(ex.default); } catch (_) { /* TDZ */ }
      // webpack 5 ESM exports are getters on the namespace object: look one
      // level into named exports too.
      try {
        var keys = Object.keys(ex);
        for (var k = 0; k < keys.length && k < 50; k++) {
          if (keys[k] === 'default') continue;
          var v = ex[keys[k]];
          if (v && (typeof v === 'object' || typeof v === 'function') && cands.indexOf(v) < 0) cands.push(v);
        }
      } catch (_) { /* TDZ or getter threw */ }
      for (var i = 0; i < cands.length; i++) {
        var c = cands[i];
        if (!c || (typeof c !== 'object' && typeof c !== 'function')) continue;
        try {
          if (isFn(c.encryptParam) && isFn(c.decryptResp) && isFn(c._request) && !seen(c)) { patchApiClass(cap, c); st.shapes['api-class'] = 1; }
          else if (isFn(c.encodeAES) && isFn(c.decodeAES) && isFn(c.getSecretKey) && !seen(c)) { patchSessionCipher(cap, c); st.shapes['session-cipher'] = 1; }
          else if (c.ModuleContainer && isFn(c.define) && isFn(c.ModuleContainer.resolve) && !seen(c.ModuleContainer)) { patchContainer(cap, c.ModuleContainer); st.shapes['di-container'] = 1; }
          else if (findSyncEncoder(c, function (proto) { patchInstance(cap, proto, ENCODER_SERVICE); })) st.shapes[ENCODER_SERVICE] = 1;
        } catch (e) {
          // Exports that are cross-origin Window proxies throw on any read.
          if (!(e && e.name === 'SecurityError')) cap.error('onModule:' + id, e);
        }
      }
    }

    function wrapFactory(id, f) {
      if (!isFn(f) || f.__zalorHooked) return f;
      var w = function (module, exports, req) {
        if (isFn(req) && st.reqs.indexOf(req) < 0) adoptRequire(req, null);
        var r = f.apply(this, arguments);
        try { onModule(id, module); } catch (_) { /* ignore */ }
        return r;
      };
      w.__zalorHooked = true;
      return w;
    }

    function wrapChunk(chunk) {
      var mods = chunk && chunk[1];
      if (!mods || typeof mods !== 'object') return;
      if (Array.isArray(mods)) {
        for (var i = 0; i < mods.length; i++) mods[i] = wrapFactory(i, mods[i]);
        return;
      }
      for (var id in mods) {
        if (Object.prototype.hasOwnProperty.call(mods, id)) mods[id] = wrapFactory(id, mods[id]);
      }
    }

    function adoptRequire(req, name) {
      if (st.reqs.indexOf(req) >= 0) return;
      st.reqs.push(req);
      try {
        var m = req.m || {};
        var c = req.c || null;
        var ran = 0;
        for (var id in m) {
          if (Object.prototype.hasOwnProperty.call(m, id) && !(c && c[id])) m[id] = wrapFactory(id, m[id]);
        }
        if (c) {
          for (var cid in c) {
            if (!Object.prototype.hasOwnProperty.call(c, cid)) continue;
            ran++;
            if (c[cid] && (c[cid].l || c[cid].loaded || c[cid].exports)) onModule(cid, c[cid]);
          }
        }
        cap.emit('hook.installed', { fn: 'webpack-require', global: name, modules: Object.keys(m).length, installed: ran, has_cache: !!c });
      } catch (e) { cap.error('webpack.adopt', e); }
    }

    function isV5(name, push) {
      return /^webpackChunk/.test(name) || /^bound /.test(String(push && push.name));
    }

    function probe(name, arr) {
      var id = 'zalor-capture-probe-' + Math.random().toString(16).slice(2);
      try {
        if (isV5(name, arr.push)) {
          arr.push([[id], {}, function (req) { adoptRequire(req, name); }]);
        } else {
          var mods = {};
          mods[id] = function (module, exports, req) { adoptRequire(req, name); };
          arr.push([[id], mods, [[id]]]);
        }
      } catch (e) { cap.error('webpack.probe:' + name, e); }
    }

    function trapArray(name, arr) {
      if (st.arrays.indexOf(arr) >= 0) return;
      st.arrays.push(arr);
      for (var i = 0; i < arr.length; i++) wrapChunk(arr[i]);
      var cur = arr.push;
      if (cur === Array.prototype.push) {
        // Runtime not loaded yet: chunks queue into the array. The runtime binds
        // the pre-runtime push as its parent push, then assigns its own.
        var runtimePush = null;
        var basePush = function () {
          for (var j = 0; j < arguments.length; j++) wrapChunk(arguments[j]);
          return Array.prototype.push.apply(this, arguments);
        };
        var livePush = function () {
          for (var j = 0; j < arguments.length; j++) wrapChunk(arguments[j]);
          return runtimePush.apply(this, arguments);
        };
        Object.defineProperty(arr, 'push', {
          configurable: true,
          enumerable: false,
          get: function () { return runtimePush ? livePush : basePush; },
          set: function (fn) {
            runtimePush = fn;
            Promise.resolve().then(function () { probe(name, arr); });
          }
        });
        cap.emit('hook.installed', { fn: 'webpack-global', global: name, live: false, queued: arr.length });
      } else {
        var wrapped = function () {
          for (var j = 0; j < arguments.length; j++) wrapChunk(arguments[j]);
          return cur.apply(this, arguments);
        };
        try { Object.defineProperty(wrapped, 'name', { value: cur.name }); } catch (_) { /* ignore */ }
        arr.push = wrapped;
        cap.emit('hook.installed', { fn: 'webpack-global', global: name, live: true, v5: isV5(name, cur) });
        probe(name, arr);
      }
    }

    function scan() {
      var keys;
      try { keys = Object.keys(root); } catch (_) { return; }
      for (var i = 0; i < keys.length; i++) {
        if (!WEBPACK_GLOBAL.test(keys[i])) continue;
        var v;
        try { v = root[keys[i]]; } catch (_) { continue; }
        if (Array.isArray(v)) trapArray(keys[i], v);
      }
    }

    return { scan: scan, trapArray: trapArray, adoptRequire: adoptRequire, state: st };
  }

  function installWebpackDiscovery(cap, isWorker) {
    var wp = createWebpackHooks(cap);
    var t0 = now();
    wp.scan();
    if (!isWorker && root.document) {
      // A script's `load` event fires right after it ran, before the next one.
      root.document.addEventListener('load', function (ev) {
        if (ev.target && ev.target.tagName === 'SCRIPT') wp.scan();
      }, true);
      root.document.addEventListener('DOMContentLoaded', wp.scan, true);
      root.addEventListener('load', wp.scan, true);
    }
    if (isWorker && isFn(root.importScripts)) {
      var oImport = root.importScripts;
      root.importScripts = function () {
        try { return oImport.apply(this, arguments); } finally { wp.scan(); }
      };
    }
    // Scan every 250 ms for 30 s, then every 2 s for 20 more minutes. Report
    // what was found after 20 s.
    var ticks = 0;
    var reported = false;
    function tick() {
      ticks++;
      wp.scan();
      if (!reported && now() - t0 > (cfg.statusMs || 20000)) {
        reported = true;
        cap.emit('hook.status', { fn: 'webpack', arrays: wp.state.arrays.length, runtimes: wp.state.reqs.length, shapes: Object.keys(wp.state.shapes) });
      }
      if (ticks < 720) setTimeout(tick, ticks < 120 ? 250 : 2000);
    }
    setTimeout(tick, 250);
    return wp;
  }

  // ------------------------------------------------------------------ main

  var isWorker = typeof root.WorkerGlobalScope !== 'undefined' && root instanceof root.WorkerGlobalScope;
  var cap = createCapture(function (text) { bind(text); });
  var href = '';
  try { href = String(root.location && root.location.href).split('?')[0]; } catch (_) { /* ignore */ }
  cap.emit('capture.start', { scope: isWorker ? 'worker' : 'page', mode: cfg.mode || null, href: href, ua: root.navigator && root.navigator.userAgent, capture_version: VERSION, top: !isWorker && root.top === root });
  var installed = [];
  var steps = [
    ['subtle', function () { return hookSubtle(cap); }],
    ['wasm', function () { return hookWasm(cap); }],
    ['worker', function () { return isWorker ? false : hookWorker(cap); }],
    ['webpack', function () { installWebpackDiscovery(cap, isWorker); return true; }]
  ];
  steps.forEach(function (s) {
    try { if (s[1]()) installed.push(s[0]); } catch (e) { cap.error('install:' + s[0], e); }
  });
  cap.emit('hook.installed', { fn: 'base', scope: isWorker ? 'worker' : 'page', hooks: installed });
  try {
    root.addEventListener('pagehide', cap.flush);
    root.addEventListener('beforeunload', cap.flush);
  } catch (_) { /* ignore */ }
})(typeof self !== 'undefined' ? self : globalThis, typeof __zalorWebCfg !== 'undefined' ? __zalorWebCfg : null);
