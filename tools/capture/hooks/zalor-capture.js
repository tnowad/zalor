/*
 * zalor-capture: traffic and crypto-boundary hooks for the official Zalo PC client.
 *
 * Loaded by patch-zalor-capture.js as the first <script> of login.html, index.html,
 * child.html, shared-worker.html and compact-app.html, and through importScripts()
 * at the top of the trust worker.
 *
 * Inert unless the patched preload exposed `window.__zalorCaptureSink` (it only
 * does that when ZALOR_CAPTURE is set or the flag file exists). In a worker it is
 * inert unless the page wrapper started the worker with `#zalor-capture`.
 *
 * It never opens a connection: events go to the preload sink (pages) or to the
 * parent page through postMessage (workers). Redaction happens in the preload.
 */
(function (root) {
  'use strict';

  var VERSION = 1;
  var MAX_TEXT = 4 * 1024 * 1024;
  var MAX_BYTES = 1024 * 1024;
  var MAX_WASM_ARG = 4 * 1024 * 1024;
  // Binary fetch/XHR response bodies (Sync V2 batch files from
  // transfersync.zaloapp.com/api/<token>/download) are sent whole, as
  // `body_bin`. The preload sink stores them as 0600 .bin files in raw mode and
  // keeps only size and hash in redact mode. Media, fonts and wasm are skipped.
  var MAX_BIN = 64 * 1024 * 1024;
  var BIN_SKIP_CT = /^(?:image|audio|video|font)\/|wasm/i;
  var FLUSH_MS = 200;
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
  var TRACKED_WORKERS = /trust-worker/;
  var LOGIN_PATH = /\/api\/(?:login|register|v2\/login|exta|devices|session|enterprise\/login)\/([A-Za-z0-9_/-]+)/;

  // ---------------------------------------------------------------- encoding

  function now() {
    try { return root.performance.timeOrigin + root.performance.now(); } catch (_) { return Date.now(); }
  }

  function b64(u8) {
    var out = '';
    for (var i = 0; i < u8.length; i += 0x8000) {
      out += String.fromCharCode.apply(null, u8.subarray(i, Math.min(i + 0x8000, u8.length)));
    }
    return root.btoa ? root.btoa(out) : Buffer.from(out, 'binary').toString('base64');
  }

  function unb64(s) {
    var bin = root.atob ? root.atob(s) : Buffer.from(s, 'base64').toString('binary');
    var u8 = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) u8[i] = bin.charCodeAt(i);
    return u8;
  }

  function hex(u8) {
    var s = '';
    for (var i = 0; i < u8.length; i++) s += (u8[i] < 16 ? '0' : '') + u8[i].toString(16);
    return s;
  }

  function asBytes(v) {
    if (!v) return null;
    if (v instanceof Uint8Array) return v;
    if (typeof ArrayBuffer !== 'undefined') {
      if (v instanceof ArrayBuffer) return new Uint8Array(v);
      if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
    }
    // Cross-realm buffers (contextBridge, workers) fail instanceof.
    var tag = Object.prototype.toString.call(v);
    if (tag === '[object ArrayBuffer]') return new Uint8Array(v);
    if (/^\[object (?:Uint8|Int8|Uint8Clamped|Uint16|Int16|Uint32|Int32|Float32|Float64|BigInt64|BigUint64)Array\]$/.test(tag) || tag === '[object DataView]') {
      return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
    }
    return null;
  }

  function binField(u8) {
    var cut = u8.length > MAX_BIN;
    var out = { $b64: b64(cut ? u8.subarray(0, MAX_BIN) : u8), len: u8.length };
    if (cut) out.truncated = true;
    return out;
  }

  function bytesField(u8, cap) {
    var limit = cap || MAX_BYTES;
    var cut = u8.length > limit;
    var out = { $b64: b64(cut ? u8.subarray(0, limit) : u8), len: u8.length };
    if (cut) out.truncated = true;
    return out;
  }

  // JSON-safe deep copy taken at call time (buffers may be transferred or
  // reused later). Bytes become {$b64,len}, BigInt becomes {$bigint}.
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
      if (typeof Map !== 'undefined' && value instanceof Map) {
        var m = [];
        value.forEach(function (v, k) { m.push([safe(k, depth + 1, seen), safe(v, depth + 1, seen)]); });
        return { $map: m };
      }
      if (typeof Set !== 'undefined' && value instanceof Set) {
        var st = [];
        value.forEach(function (v) { st.push(safe(v, depth + 1, seen)); });
        return { $set: st };
      }
      if (typeof Promise !== 'undefined' && value instanceof Promise) return '[promise]';
      var out = {};
      var keys = Object.keys(value);
      for (var j = 0; j < keys.length && j < 2000; j++) {
        var k = keys[j];
        var v;
        try { v = value[k]; } catch (_) { v = '[getter threw]'; }
        out[k] = safe(v, depth + 1, seen);
      }
      // wasm-bindgen wrapper objects keep their data behind prototype getters.
      var bindgenOnly = keys.every(function (k) { return k === '__wbg_ptr' || k === 'ptr'; });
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
    try { return new TextDecoder('utf-8').decode(u8); } catch (_) { return null; }
  }

  // ------------------------------------------------------------------- URLs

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

  function absUrl(url) {
    try { return new URL(String(url), root.location && root.location.href).href; } catch (_) { return String(url); }
  }

  function isHttp(url) { return /^https?:\/\//i.test(url); }

  function parseUrl(url) {
    try {
      var u = new URL(url);
      return { url: u.href, host: u.host, path: u.pathname, query: splitQuery(u.search.slice(1)) };
    } catch (_) {
      return { url: String(url), host: null, path: null, query: [] };
    }
  }

  function queryValue(pairs, name) {
    for (var i = 0; i < pairs.length; i++) if (pairs[i][0] === name) return pairs[i][1];
    return null;
  }

  // --------------------------------------------------------- websocket frames

  // Header layout from DLMS `_getHeader`: u8 version, u16 LE cmd, u8 subCmd.
  function parseWsHeader(u8) {
    if (!u8 || u8.length < 4) return null;
    return { version: u8[0], cmd: u8[1] | (u8[2] << 8), subCmd: u8[3] };
  }

  function inflate(u8, format) {
    var DS = root.DecompressionStream;
    if (!DS) return Promise.reject(new Error('no DecompressionStream'));
    var stream = new Blob([u8]).stream().pipeThrough(new DS(format));
    return new Response(stream).arrayBuffer().then(function (ab) { return new Uint8Array(ab); });
  }

  // pako.inflate defaults to zlib; try the other containers too and report
  // which one worked so a wrong guess in docs/re shows up in the capture.
  function inflateAny(u8) {
    var formats = ['deflate', 'deflate-raw', 'gzip'];
    var i = 0;
    function next(lastErr) {
      if (i >= formats.length) return Promise.reject(lastErr || new Error('inflate failed'));
      var f = formats[i++];
      return inflate(u8, f).then(function (out) { return { codec: f, bytes: out }; }, next);
    }
    return next(null);
  }

  // Independent decode of an incoming frame, following pc-network.md §3.1.
  // `subtle` is the unhooked SubtleCrypto so these calls are not re-captured.
  function decodeWsPayload(text, state, subtle) {
    var env;
    try { env = JSON.parse(text); } catch (e) { return Promise.resolve({ ok: false, stage: 'envelope', error: String(e.message) }); }
    var info = { ok: false, encrypt: env && env.encrypt, error_code: env && env.error_code };
    if (env && typeof env.key === 'string') { state.key = env.key; info.has_key = true; }
    if (!env || env.data === undefined || env.data === null) { info.ok = true; info.stage = 'no-data'; return Promise.resolve(info); }
    var enc = env.encrypt;
    if (enc === 0 || enc === undefined) { info.ok = true; info.stage = 'inline'; return Promise.resolve(info); }
    var pipeline;
    if (enc === 1) {
      pipeline = inflateAny(unb64(String(env.data))).then(function (r) { info.codec = r.codec; return r.bytes; });
    } else if (enc === 2 || enc === 3) {
      if (!state.key) return Promise.resolve(Object.assign(info, { stage: 'key', error: 'no cipher key yet' }));
      var blob;
      try { blob = unb64(decodeURIComponent(String(env.data))); } catch (e) { return Promise.resolve(Object.assign(info, { stage: 'base64', error: String(e.message) })); }
      if (blob.length < 48) return Promise.resolve(Object.assign(info, { stage: 'length', error: 'blob < 48 bytes' }));
      var iv = blob.slice(0, 16);
      var aad = blob.slice(16, 32);
      var ct = blob.slice(32);
      info.iv_hex = hex(iv);
      info.aad_hex = hex(aad);
      var alg = { name: 'AES-GCM', iv: iv, additionalData: aad, tagLength: 128 };
      pipeline = subtle.importKey('raw', unb64(state.key), alg, false, ['decrypt'])
        .then(function (k) { return subtle.decrypt(alg, k, ct); })
        .then(function (pt) {
          var u8 = new Uint8Array(pt);
          if (enc === 3) { info.codec = 'none'; return u8; }
          return inflateAny(u8).then(function (r) { info.codec = r.codec; return r.bytes; });
        });
    } else {
      return Promise.resolve(Object.assign(info, { stage: 'encrypt', error: 'unknown encrypt type' }));
    }
    return pipeline.then(function (bytes) {
      info.ok = true;
      info.stage = 'decoded';
      info.decoded_text = utf8Decode(bytes);
      return info;
    }, function (e) {
      info.stage = 'decrypt';
      info.error = String((e && e.message) || e);
      return info;
    });
  }

  // ------------------------------------------------------------------ capture

  function createCapture(writeLines, ctxFn) {
    var seq = 0;
    var queue = [];
    var timer = null;

    function flush() {
      timer = null;
      if (!queue.length) return;
      var batch = queue.join('\n');
      queue = [];
      try { writeLines(batch); } catch (_) { /* sink gone */ }
    }

    function emit(kind, fields, t) {
      var ev = { v: VERSION, t: t || now(), seq: ++seq, ctx: ctxFn(), kind: kind };
      if (fields) for (var k in fields) if (Object.prototype.hasOwnProperty.call(fields, k)) ev[k] = fields[k];
      var line;
      try { line = JSON.stringify(ev); } catch (e) {
        line = JSON.stringify({ v: VERSION, t: ev.t, seq: ev.seq, ctx: ev.ctx, kind: 'capture.error', where: 'serialize:' + kind, error: String(e.message) });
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

  // Small bounded map for linking ciphertexts to the events that produced them.
  function LinkIndex(cap) {
    this.cap = cap;
    this.map = new Map();
  }
  LinkIndex.prototype.set = function (k, v) {
    if (typeof k !== 'string' || !k) return;
    this.map.set(k, v);
    if (this.map.size > this.cap) this.map.delete(this.map.keys().next().value);
  };
  LinkIndex.prototype.get = function (k) { return typeof k === 'string' ? this.map.get(k) : undefined; };

  // ------------------------------------------------------------------- hooks

  function hookXhr(cap, links, login) {
    var X = root.XMLHttpRequest;
    if (!X) return 'no XMLHttpRequest';
    if (X.prototype.__zalorHooked) return 'already hooked';
    var P = X.prototype;
    var oOpen = P.open;
    var oSend = P.send;
    var oSet = P.setRequestHeader;
    var nextId = 0;
    P.__zalorHooked = true;

    P.open = function (method, url) {
      try { this.__zc = { id: 'x' + (++nextId), method: String(method || 'GET').toUpperCase(), url: absUrl(url), headers: {} }; } catch (_) { /* ignore */ }
      return oOpen.apply(this, arguments);
    };
    P.setRequestHeader = function (k, v) {
      try { if (this.__zc) this.__zc.headers[k] = String(v); } catch (_) { /* ignore */ }
      return oSet.apply(this, arguments);
    };
    P.send = function (body) {
      var xhr = this;
      var z = xhr.__zc;
      if (z && isHttp(z.url)) {
        try {
          z.t0 = now();
          var u = parseUrl(z.url);
          var b = describeBody(body);
          var fields = { id: z.id, method: z.method, url: u.url, host: u.host, path: u.path, query: u.query, headers: z.headers, body: b };
          linkRequest(fields, u.query, b && b.form, links);
          cap.emit('http.request', fields, z.t0);
          login.onRequest(u, z.id);
          // readystatechange(4) fires before `load`, i.e. before the app's
          // onload handler decrypts the response.
          xhr.addEventListener('readystatechange', function () {
            if (xhr.readyState !== 4 || z.done) return;
            z.done = true;
            try { emitXhrResponse(cap, links, xhr, z); } catch (e) { cap.error('xhr.response', e); }
          });
        } catch (e) { cap.error('xhr.send', e); }
      }
      return oSend.apply(this, arguments);
    };
  }

  function describeBody(body) {
    if (body === undefined || body === null) return null;
    if (typeof body === 'string') {
      var out = { type: 'text', len: body.length, body_text: body.length > MAX_TEXT ? body.slice(0, MAX_TEXT) : body };
      if (/^[^=&\s]+=[^&]*(?:&[^=&\s]+=[^&]*)*$/.test(body.slice(0, 4096))) out.form = splitQuery(body);
      return out;
    }
    if (typeof URLSearchParams !== 'undefined' && body instanceof URLSearchParams) {
      var s = body.toString();
      return { type: 'urlsearchparams', len: s.length, form: splitQuery(s) };
    }
    if (typeof FormData !== 'undefined' && body instanceof FormData) {
      var fields = [];
      body.forEach(function (v, k) {
        if (typeof v === 'string') fields.push([k, v.length > 65536 ? v.slice(0, 65536) : v]);
        else fields.push([k, '[file name=' + (v && v.name) + ' size=' + (v && v.size) + ' type=' + (v && v.type) + ']']);
      });
      return { type: 'formdata', form: fields };
    }
    if (typeof Blob !== 'undefined' && body instanceof Blob) return { type: 'blob', len: body.size, content_type: body.type };
    var bytes = asBytes(body);
    if (bytes) return { type: 'bytes', len: bytes.length, bytes: bytesField(bytes, 256 * 1024) };
    return { type: typeof body };
  }

  function linkRequest(fields, query, form, links) {
    var p = queryValue(query, 'params') || (form ? queryValue(form, 'params') : null);
    if (!p) return;
    var enc = links.encode.get(p);
    if (enc !== undefined) fields.plain_seq = enc;
    var ep = links.encryptParam.get(p);
    if (ep !== undefined) fields.encrypt_param_seq = ep;
  }

  function emitXhrResponse(cap, links, xhr, z) {
    var fields = { id: z.id, status: xhr.status, status_text: xhr.statusText, duration_ms: Math.round(now() - z.t0), response_url: xhr.responseURL || null, response_type: xhr.responseType || 'text' };
    try { fields.content_type = xhr.getResponseHeader('content-type'); } catch (_) { /* ignore */ }
    var rt = xhr.responseType;
    if (rt === '' || rt === 'text') {
      var txt = xhr.responseText || '';
      fields.len = txt.length;
      fields.body_text = txt.length > MAX_TEXT ? txt.slice(0, MAX_TEXT) : txt;
      if (txt.length > MAX_TEXT) fields.truncated = true;
      indexResponse(links, txt, z.id);
    } else if (rt === 'json') {
      try { fields.body_text = JSON.stringify(xhr.response); } catch (_) { /* ignore */ }
    } else if (rt === 'arraybuffer') {
      var u8 = asBytes(xhr.response);
      if (u8 && !BIN_SKIP_CT.test(fields.content_type || '')) { fields.len = u8.length; fields.body_bin = binField(u8); }
      else if (u8) fields.len = u8.length;
    } else if (rt === 'blob' && xhr.response) {
      var blob = xhr.response;
      fields.len = blob.size;
      if (!BIN_SKIP_CT.test(fields.content_type || blob.type || '') && typeof blob.arrayBuffer === 'function') {
        var tb = now();
        blob.arrayBuffer().then(function (ab) {
          fields.body_bin = binField(new Uint8Array(ab));
          fields.body_ms = Math.round(now() - tb);
          cap.emit('http.response', fields);
        }, function () { cap.emit('http.response', fields); });
        return;
      }
    }
    cap.emit('http.response', fields);
  }

  function indexResponse(links, txt, id) {
    if (!txt || txt.charAt(0) !== '{') return;
    try {
      var j = JSON.parse(txt);
      if (j && typeof j.data === 'string') links.response.set(j.data, id);
    } catch (_) { /* not JSON */ }
  }

  function hookFetch(cap, login) {
    var of = root.fetch;
    if (typeof of !== 'function') return 'no fetch';
    if (of.__zalorHooked) return 'already hooked';
    var nextId = 0;
    var wrapped = function (input, init) {
      var url;
      try { url = absUrl(typeof input === 'string' ? input : (input && input.url) || String(input)); } catch (_) { url = ''; }
      if (!isHttp(url)) return of.apply(root, arguments);
      var id = 'f' + (++nextId);
      var t0 = now();
      try {
        var method = String((init && init.method) || (input && input.method) || 'GET').toUpperCase();
        var u = parseUrl(url);
        cap.emit('http.request', { id: id, api: 'fetch', method: method, url: u.url, host: u.host, path: u.path, query: u.query, body: describeBody(init && init.body) }, t0);
        login.onRequest(u, id);
      } catch (e) { cap.error('fetch.request', e); }
      var p = of.apply(root, arguments);
      p.then(function (resp) {
        var fields = { id: id, status: resp.status, duration_ms: Math.round(now() - t0), response_url: resp.url };
        var ctype = '';
        try { ctype = resp.headers.get('content-type') || ''; fields.content_type = ctype; } catch (_) { /* ignore */ }
        if (/json|text|javascript/.test(ctype)) {
          resp.clone().text().then(function (txt) {
            fields.len = txt.length;
            fields.body_text = txt.length > MAX_TEXT ? txt.slice(0, MAX_TEXT) : txt;
            cap.emit('http.response', fields);
          }, function () { cap.emit('http.response', fields); });
        } else if (!BIN_SKIP_CT.test(ctype) && resp.status !== 204 && resp.body !== null) {
          // Binary body (Sync V2 batch file): read a clone, so the app's own
          // read is not affected; body_ms is the download time after headers.
          var tb = now();
          resp.clone().arrayBuffer().then(function (ab) {
            var u8 = new Uint8Array(ab);
            fields.len = u8.length;
            fields.body_bin = binField(u8);
            fields.body_ms = Math.round(now() - tb);
            cap.emit('http.response', fields);
          }, function (e) {
            fields.body_error = String((e && e.message) || e);
            cap.emit('http.response', fields);
          });
        } else {
          cap.emit('http.response', fields);
        }
      }, function (e) { cap.emit('http.response', { id: id, error: String((e && e.message) || e) }); });
      return p;
    };
    wrapped.__zalorHooked = true;
    root.fetch = wrapped;
  }

  // Events per socket: ws.connect (before the real constructor runs), then
  // ws.open (constructed) or ws.error stage=ctor (constructor threw), then
  // ws.connected (`open` event), ws.send/ws.recv, ws.error stage=event, ws.close.
  function hookWebSocket(cap, subtle) {
    var WS = root.WebSocket;
    if (!WS) { cap.emit('hook.installed', { fn: 'websocket', ok: false, reason: 'no WebSocket' }); return 'no WebSocket'; }
    if (WS.__zalorHooked) return 'already hooked';
    var nextSock = 0;

    function frameFields(sock, data) {
      var u8 = asBytes(data);
      if (!u8) return { sock: sock, text_frame: typeof data === 'string' ? data : String(data) };
      var header = parseWsHeader(u8);
      return { sock: sock, len: u8.length, raw: bytesField(u8), header: header, payload_text: u8.length > 4 ? utf8Decode(u8.subarray(4)) : '' };
    }

    var Z = function (url, protocols) {
      var sock = 's' + (++nextSock);
      var t0 = now();
      try { cap.emit('ws.connect', { sock: sock, url: String(url), has_protocols: protocols !== undefined }, t0); } catch (e) { cap.error('ws.connect', e); }
      var ws;
      try {
        ws = protocols === undefined ? new WS(url) : new WS(url, protocols);
      } catch (e) {
        try { cap.emit('ws.error', { sock: sock, stage: 'ctor', error: String((e && (e.name + ': ' + e.message)) || e) }); } catch (_) { /* ignore */ }
        throw e;
      }
      var state = { key: null, frame: 0 };
      try {
        Object.defineProperty(ws, '__zc', { value: { sock: sock, state: state } });
        cap.emit('ws.open', { sock: sock, url: String(url) });
        ws.addEventListener('open', function () {
          cap.emit('ws.connected', { sock: sock, protocol: ws.protocol || '', ms: Math.round(now() - t0) });
        });
        ws.addEventListener('message', function (ev) {
          var t = now();
          var fields;
          try { fields = frameFields(sock, ev.data); fields.dir = 'in'; fields.frame = ++state.frame; } catch (e) { cap.error('ws.recv', e); return; }
          if (fields.payload_text === undefined || fields.payload_text === null) { cap.emit('ws.recv', fields, t); return; }
          decodeWsPayload(fields.payload_text, state, subtle).then(function (info) {
            fields.decoded = info;
            cap.emit('ws.recv', fields, t);
          }, function (e) {
            fields.decoded = { ok: false, error: String(e) };
            cap.emit('ws.recv', fields, t);
          });
        });
        ws.addEventListener('close', function (ev) { cap.emit('ws.close', { sock: sock, code: ev.code, reason: ev.reason, was_clean: ev.wasClean, frames: state.frame, ms: Math.round(now() - t0) }); });
        ws.addEventListener('error', function () { cap.emit('ws.error', { sock: sock, stage: 'event', ready_state: ws.readyState }); });
        var oSend = ws.send;
        ws.send = function (data) {
          try {
            var f = frameFields(sock, data);
            f.dir = 'out';
            cap.emit('ws.send', f);
          } catch (e) { cap.error('ws.send', e); }
          return oSend.apply(ws, arguments);
        };
      } catch (e) { cap.error('ws.ctor', e); }
      return ws;
    };
    // Constructing through Z returns the real WebSocket instance, so
    // `instanceof WebSocket` and the static constants keep working.
    Z.prototype = WS.prototype;
    ['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED'].forEach(function (k) { Z[k] = WS[k]; });
    Z.__zalorHooked = true;
    root.WebSocket = Z;
    cap.emit('hook.installed', { fn: 'websocket' });
  }

  function hookSubtle(cap) {
    var SC = root.SubtleCrypto;
    if (!SC || !SC.prototype) return 'no SubtleCrypto';
    if (SC.prototype.__zalorHooked) return 'already hooked';
    var P = SC.prototype;
    var oDecrypt = P.decrypt;
    var oEncrypt = P.encrypt;
    var oImport = P.importKey;
    P.__zalorHooked = true;

    function algFields(alg) {
      var a = typeof alg === 'string' ? { name: alg } : (alg || {});
      var f = { alg: String(a.name || '') };
      var iv = asBytes(a.iv);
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
              cap.emit(kind, f, t);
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
  }

  // ------------------------------------------------------------- wasm (raw)

  function guessWasmModule(url, names) {
    if (url) {
      var m = /([A-Za-z0-9_]+?)_bg[.\w]*\.wasm/.exec(url);
      if (m) return m[1];
    }
    var all = names.join(' ');
    if (/zprotoTrust/.test(all)) return 'trusted_device_protocol';
    if (/zprotoSync2/.test(all)) return 'libzproto_wasm';
    if (/[Bb]ackup/.test(all)) return 'libzproto_backup_wasm';
    return 'unknown';
  }

  // Wraps every `zproto*` export. wasm-bindgen lowers slices to (ptr,len) pairs
  // and returns structs through a stack "retptr" taken from
  // __wbindgen_add_to_stack_pointer(-16), so: record raw numeric args, dump the
  // memory behind plausible (ptr,len) pairs before the call, and read the
  // 4-word retptr record after it. Pair detection is a heuristic.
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
    if (!WA) return 'no WebAssembly';
    if (WA.__zalorHooked) return 'already hooked';
    WA.__zalorHooked = true;
    var oInst = WA.instantiate;
    var oStream = WA.instantiateStreaming;

    function wrapResult(res, url) {
      try {
        var inst = res instanceof WA.Instance ? res : res && res.instance;
        if (!inst) return res;
        var names = Object.keys(inst.exports);
        if (!names.some(function (n) { return /^zproto/.test(n); })) return res;
        var modName = guessWasmModule(url, names);
        cap.emit('wasm.instantiate', { module: modName, url: url || null, exports: names.filter(function (n) { return /zproto/.test(n); }) });
        var proxy = Object.create(WA.Instance.prototype, { exports: { value: wrapWasmExports(cap, inst.exports, modName), enumerable: true } });
        return res instanceof WA.Instance ? proxy : { instance: proxy, module: res.module };
      } catch (e) {
        cap.error('wasm.wrap', e);
        return res;
      }
    }

    WA.instantiate = function (src) {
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
  }

  // ------------------------------------------------------- workers (pages)

  function hookWorker(cap, forward) {
    var W = root.Worker;
    if (!W) return 'no Worker';
    if (W.__zalorHooked) return 'already hooked';
    var nextWid = 0;
    var Z = function (url, opts) {
      var href = String(url);
      var tracked = TRACKED_WORKERS.test(href);
      // The patched trust worker only loads the hooks when it sees this marker.
      var real = tracked ? href + (href.indexOf('#') < 0 ? '#' : '&') + 'zalor-capture' : url;
      var w = opts === undefined ? new W(real) : new W(real, opts);
      if (!tracked) return w;
      var wid = 'w' + (++nextWid);
      var pending = {};
      try {
        cap.emit('worker.create', { wid: wid, url: href });
        w.addEventListener('message', function (ev) {
          var d = ev.data;
          if (d && typeof d === 'object' && typeof d.__zalorCapture === 'string') { forward(d.__zalorCapture); return; }
          if (!d || typeof d !== 'object' || d.id === undefined || d.isEvent) return;
          var call = pending[d.id];
          delete pending[d.id];
          var f = { wid: wid, rpc_id: d.id, method: call ? call.method : null };
          if (call) f.ms = Math.round(now() - call.t0);
          if (d.error) f.error = safe(d.error); else f.result = safe(d.result);
          cap.emit('worker.result', f);
        });
        var oPost = w.postMessage;
        w.postMessage = function (msg) {
          try {
            if (msg && typeof msg === 'object' && msg.method !== undefined && msg.id !== undefined) {
              pending[msg.id] = { method: msg.method, t0: now() };
              cap.emit('worker.call', { wid: wid, rpc_id: msg.id, method: String(msg.method), params: safe(msg.params) });
            }
          } catch (e) { cap.error('worker.post', e); }
          return oPost.apply(w, arguments);
        };
      } catch (e) { cap.error('worker.ctor', e); }
      return w;
    };
    Z.prototype = W.prototype;
    Z.__zalorHooked = true;
    root.Worker = Z;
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

  // API class (DLMS module fBUP, `n.default=pe`): pre-login ParamCipher
  // requests (encryptParam/decryptResp) and the commandId of every request.
  function patchApiClass(cap, links, login, api) {
    wrapMethod(api, 'encryptParam', function (orig) {
      return function (params, apiName) {
        var plain = safe(params);
        var t = now();
        var p = orig.apply(this, arguments);
        if (promiseLike(p)) {
          p.then(function (r) {
            var sent = r && r.params;
            var seq = cap.emit('api.encrypt_param', { api_name: apiName === undefined ? null : apiName, plain: plain, sent: safe(sent), enk: r ? r.enk : null }, t);
            if (sent && typeof sent.params === 'string') links.encryptParam.set(sent.params, seq);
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
            login.onPlain(rec.plain);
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

  // Session cipher (AES-CBC, key = base64(zpw_enk), zero IV). Module `z0WU` in
  // older builds, `z/wE` in 26.11.20; found by shape, never by id.
  //
  // The bundle's `decodeAES(e, t=0)` / `encodeAES(e, t=0)` call themselves
  // through `this` up to 3 more times when they throw (no key yet, bad input),
  // so a retry reaches this wrapper again. Only the outermost call emits an
  // event, with `attempts` = how many times the original ran.
  function patchSessionCipher(cap, links, z) {
    function key(self) {
      try { return self.getSecretKey(); } catch (_) { return null; }
    }
    function collapse(orig, emitFn) {
      var active = null;
      return function () {
        if (active) { active.attempts++; return orig.apply(this, arguments); }
        var rec = { attempts: 1 };
        active = rec;
        var r;
        try { r = orig.apply(this, arguments); } finally { active = null; }
        emitFn(this, arguments, r, rec.attempts);
        return r;
      };
    }
    wrapMethod(z, 'encodeAES', function (orig) {
      return collapse(orig, function (self, args, r, attempts) {
        try {
          var plain = args[0];
          var seq = cap.emit('session.encode_aes', { plain: typeof plain === 'string' ? plain : safe(plain), cipher: r, key: key(self), ok: r !== null && r !== undefined, attempts: attempts });
          links.encode.set(r, seq);
        } catch (e) { cap.error('session.encode_aes', e); }
      });
    });
    wrapMethod(z, 'decodeAES', function (orig) {
      return collapse(orig, function (self, args, r, attempts) {
        try {
          var cipher = args[0];
          var f = { cipher: cipher, plain: r, key: key(self), ok: r !== null && r !== undefined, attempts: attempts };
          var rid = links.response.get(cipher);
          if (rid !== undefined) f.response_id = rid;
          cap.emit('session.decode_aes', f);
        } catch (e) { cap.error('session.decode_aes', e); }
      });
    });
    cap.emit('hook.installed', { fn: 'session-cipher' });
  }

  // ------------------------------------------------- bootstrap milestones
  //
  // After getLoginInfo, `authenticate()` runs fetchLoginInfo ->
  // _checkNeedResetBeforeStartDb -> waitForDBMigrate -> tryEncryptFastTrack ->
  // sfMigrate.start(migrate_db_sf) -> sfMigrate.wait() -> IndexedDB
  // re-encryption, and only then setEndpoints(..., zpw_ws), setDecryptKey(zpw_enk)
  // and mergeServicesMap_v3(new, v3). Without these the websocket is never
  // created. Every target is found by method names, on a module export, its
  // prototype, or an instance resolved through the DI container.

  function keyInfo(k) {
    var f = { has_key: !!k, key_type: k === null ? 'null' : typeof k };
    if (typeof k === 'string') {
      f.key_len = k.length;
      if (/^[A-Za-z0-9+/]+={0,2}$/.test(k) && k.length % 4 === 0) f.key_bytes = k.length / 4 * 3 - (/==$/.test(k) ? 2 : /=$/.test(k) ? 1 : 0);
    }
    return f;
  }

  function shapeOf(v) {
    if (v === null || v === undefined) return null;
    if (Array.isArray(v)) return { type: 'array', len: v.length };
    if (typeof v === 'object') return { type: 'object', keys: Object.keys(v).slice(0, 200) };
    if (typeof v === 'string') return { type: 'string', len: v.length };
    return { type: typeof v };
  }

  function createMilestones(cap) {
    var done = typeof WeakSet !== 'undefined' ? new WeakSet() : null;
    var nextCall = 0;

    function own(holder, name) {
      try {
        var d = Object.getOwnPropertyDescriptor(holder, name);
        return !!(d && isFn(d.value));
      } catch (_) { return false; }
    }

    // A call that returns a promise: db.begin, then db.end or db.error. A
    // missing db.end in a capture is the step where the bootstrap stalled.
    function dbWrapper(fnName) {
      return function (orig) {
        return function () {
          var call = ++nextCall;
          var t0 = now();
          try { cap.emit('db.begin', { fn: fnName, call: call, argc: arguments.length }, t0); } catch (_) { /* ignore */ }
          var r;
          try { r = orig.apply(this, arguments); } catch (e) {
            cap.emit('db.error', { fn: fnName, call: call, phase: 'throw', ms: Math.round(now() - t0), error: String((e && e.message) || e).slice(0, 500) });
            throw e;
          }
          if (promiseLike(r)) {
            r.then(function (v) {
              var f = { fn: fnName, call: call, ms: Math.round(now() - t0) };
              if (v === null || v === undefined || typeof v === 'boolean' || typeof v === 'number') f.result = v === undefined ? null : v;
              else f.result_type = typeof v;
              cap.emit('db.end', f);
            }, function (e) {
              cap.emit('db.error', { fn: fnName, call: call, phase: 'reject', ms: Math.round(now() - t0), error: String((e && e.message) || e).slice(0, 500) });
            });
          } else {
            cap.emit('db.end', { fn: fnName, call: call, ms: Math.round(now() - t0), sync: true });
          }
          return r;
        };
      };
    }

    var targets = [
      {
        name: 'session-key', match: function (h) { return own(h, 'setDecryptKey'); },
        wrap: function (h) {
          return wrapMethod(h, 'setDecryptKey', function (orig) {
            // Never records the key itself, in any mode: only that it was set
            // and its length. The key is in session.encode_aes.key (raw mode).
            return function (k) {
              try { cap.emit('session.set_key', keyInfo(k)); } catch (e) { cap.error('session.set_key', e); }
              return orig.apply(this, arguments);
            };
          });
        }
      },
      {
        name: 'service-map', match: function (h) { return own(h, 'mergeServicesMap_v3'); },
        wrap: function (h) {
          return wrapMethod(h, 'mergeServicesMap_v3', function (orig) {
            return function (mapNew, mapV3) {
              try {
                cap.emit('config.service_map', {
                  has_new: !!mapNew, new_keys: mapNew && typeof mapNew === 'object' ? Object.keys(mapNew) : null,
                  v3_keys: mapV3 && typeof mapV3 === 'object' ? Object.keys(mapV3) : null
                });
              } catch (e) { cap.error('config.service_map', e); }
              return orig.apply(this, arguments);
            };
          });
        }
      },
      {
        name: 'endpoints', match: function (h) { return own(h, 'setEndpoints'); },
        wrap: function (h) {
          return wrapMethod(h, 'setEndpoints', function (orig) {
            // setEndpoints(zpw_chts_new, zpw_ctrs_new, legacy map, zpw_conf, zpw_ws)
            return function () {
              try {
                var args = Array.prototype.slice.call(arguments);
                var ws = args[4];
                cap.emit('config.endpoints', { args: args.map(shapeOf), ws_count: Array.isArray(ws) ? ws.length : null });
              } catch (e) { cap.error('config.endpoints', e); }
              return orig.apply(this, arguments);
            };
          });
        }
      },
      {
        name: 'db:waitForDBMigrate', match: function (h) { return own(h, 'waitForDBMigrate'); },
        wrap: function (h) { return wrapMethod(h, 'waitForDBMigrate', dbWrapper('waitForDBMigrate')); }
      },
      {
        name: 'db:tryEncryptFastTrack', match: function (h) { return own(h, 'tryEncryptFastTrack'); },
        wrap: function (h) { return wrapMethod(h, 'tryEncryptFastTrack', dbWrapper('tryEncryptFastTrack')); }
      },
      {
        // The snowflake DB migration controller (`Ge` in authenticate()):
        // start(migrate_db_sf) then wait().
        name: 'db:sf-migrate',
        match: function (h) { return own(h, 'start') && own(h, 'wait') && own(h, 'retryStart') && own(h, 'doStart'); },
        wrap: function (h) {
          var a = wrapMethod(h, 'start', dbWrapper('sf.start'));
          var b = wrapMethod(h, 'wait', dbWrapper('sf.wait'));
          return a || b;
        }
      }
    ];

    function inspect(holder, where) {
      if (!holder || (typeof holder !== 'object' && typeof holder !== 'function')) return;
      if (holder === Object.prototype || holder === Function.prototype) return;
      if (done) { if (done.has(holder)) return; done.add(holder); }
      for (var i = 0; i < targets.length; i++) {
        var t = targets[i];
        try {
          if (t.match(holder) && t.wrap(holder)) cap.emit('hook.installed', { fn: t.name, where: where });
        } catch (e) { cap.error('milestone:' + t.name, e); }
      }
    }

    // A value plus its prototype (class statics, class methods, instances).
    function inspectValue(v, where) {
      if (!v || (typeof v !== 'object' && typeof v !== 'function')) return;
      inspect(v, where);
      try {
        if (typeof v === 'function') inspect(v.prototype, where);
        else inspect(Object.getPrototypeOf(v), where);
      } catch (_) { /* ignore */ }
    }

    function inspectModule(id, ex) {
      inspectValue(ex, 'module');
      if (typeof ex !== 'object' || ex === null) return;
      var keys;
      try { keys = Object.keys(ex); } catch (_) { return; }
      for (var i = 0; i < keys.length && i < 500; i++) {
        var v;
        try { v = ex[keys[i]]; } catch (_) { continue; }   // TDZ export
        inspectValue(v, 'module');
      }
    }

    return { inspect: inspect, inspectValue: inspectValue, inspectModule: inspectModule };
  }

  function patchInstance(cap, login, inst, service) {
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
          if (service === 'key_sync') login.step('key_sync', n);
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

  // jDHv: tsyringe wrapper. Tokens are plain strings ({service, token}).
  function patchContainer(cap, login, mc, milestones) {
    function tokenOf(x) { return typeof x === 'string' ? x : (x && typeof x.token === 'string' ? x.token : null); }
    ['resolve', 'resolveToken', 'resolveIfExist'].forEach(function (name) {
      wrapMethod(mc, name, function (orig) {
        return function (tok) {
          var r = orig.apply(this, arguments);
          try {
            var t = tokenOf(tok);
            if (t && DI_TARGETS[t] && r && !r.__zalorHooked) patchInstance(cap, login, r, t);
            else if (r && typeof r === 'object' && !r.__zalorHooked && isSyncEncoder(r)) patchInstance(cap, login, r, ENCODER_SERVICE);
            if (milestones && r && typeof r === 'object') milestones.inspectValue(r, 'di');
          } catch (e) { cap.error('di.resolve', e); }
          return r;
        };
      });
    });
    cap.emit('hook.installed', { fn: 'di-container' });
  }

  function hookWebpack(cap, links, login) {
    var NAME = 'webpackJsonp';
    var milestones = createMilestones(cap);
    var st = { req: null, done: typeof WeakSet !== 'undefined' ? new WeakSet() : null };

    function seen(obj) {
      if (!st.done) return false;
      if (st.done.has(obj)) return true;
      st.done.add(obj);
      return false;
    }

    function onModule(id, module) {
      var ex = module && module.exports;
      if (!ex || (typeof ex !== 'object' && typeof ex !== 'function')) return;
      var cands = [ex];
      try { if (ex.default && ex.default !== ex) cands.push(ex.default); } catch (_) { /* TDZ */ }
      for (var i = 0; i < cands.length; i++) {
        var c = cands[i];
        if (!c || (typeof c !== 'object' && typeof c !== 'function')) continue;
        try {
          if (isFn(c.encryptParam) && isFn(c.decryptResp) && isFn(c._request) && !seen(c)) patchApiClass(cap, links, login, c);
          else if (isFn(c.encodeAES) && isFn(c.decodeAES) && isFn(c.getSecretKey) && !seen(c)) patchSessionCipher(cap, links, c);
          else if (c.ModuleContainer && isFn(c.define) && isFn(c.ModuleContainer.resolve) && !seen(c.ModuleContainer)) patchContainer(cap, login, c.ModuleContainer, milestones);
        } catch (e) { cap.error('onModule:' + id, e); }
      }
      try { findSyncEncoder(ex, function (proto) { patchInstance(cap, login, proto, ENCODER_SERVICE); }); } catch (e) { cap.error('encoder:' + id, e); }
      try { milestones.inspectModule(id, ex); } catch (e) { cap.error('milestones:' + id, e); }
    }

    function wrapFactory(id, f) {
      if (!isFn(f) || f.__zalorHooked) return f;
      var w = function (module, exports, req) {
        if (!st.req && isFn(req)) adoptRequire(req);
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
      for (var id in mods) {
        if (Object.prototype.hasOwnProperty.call(mods, id)) mods[id] = wrapFactory(id, mods[id]);
      }
    }

    // With __webpack_require__ in hand: wrap factories of the runtime chunk
    // that have not run yet, and inspect the modules that already ran.
    function adoptRequire(req) {
      if (st.req) return;
      st.req = req;
      try {
        var m = req.m || {};
        var c = req.c || {};
        for (var id in m) {
          if (Object.prototype.hasOwnProperty.call(m, id) && !c[id]) m[id] = wrapFactory(id, m[id]);
        }
        for (var cid in c) {
          if (Object.prototype.hasOwnProperty.call(c, cid) && c[cid].l) onModule(cid, c[cid]);
        }
        cap.emit('hook.installed', { fn: 'webpack-require', modules: Object.keys(m).length, installed: Object.keys(c).length });
      } catch (e) { cap.error('webpack.adopt', e); }
    }

    // A chunk with an entry module gets __webpack_require__ once the runtime
    // is live (webpack 4 executes `executeModules` of pushed chunks).
    function probe(arr) {
      if (st.req) return;
      var id = 'zalor-capture-probe-' + Math.random().toString(16).slice(2);
      var mods = {};
      mods[id] = function (module, exports, req) { adoptRequire(req); };
      try { arr.push([[id], mods, [[id]]]); } catch (e) { cap.error('webpack.probe', e); }
    }

    var existing = root[NAME];
    if (Array.isArray(existing) && existing.push !== Array.prototype.push) {
      probe(existing);
      return;
    }
    var arr = Array.isArray(existing) ? existing : [];
    for (var i = 0; i < arr.length; i++) wrapChunk(arr[i]);
    var runtimePush = null;
    // Before the runtime runs, chunks queue into the array. The runtime binds the
    // pre-runtime push as its parent push (so this one must not recurse into
    // runtimePush), then assigns its own jsonp callback.
    var basePush = function () {
      for (var i = 0; i < arguments.length; i++) wrapChunk(arguments[i]);
      return Array.prototype.push.apply(this, arguments);
    };
    var livePush = function () {
      for (var i = 0; i < arguments.length; i++) wrapChunk(arguments[i]);
      return runtimePush.apply(this, arguments);
    };
    Object.defineProperty(arr, 'push', {
      configurable: true,
      enumerable: false,
      get: function () { return runtimePush ? livePush : basePush; },
      set: function (fn) {
        runtimePush = fn;
        Promise.resolve().then(function () { probe(arr); });
      }
    });
    root[NAME] = arr;
  }

  // ------------------------------------------------------------- login flow

  function createLoginTracker(cap) {
    var waitPaths = {};
    function step(source, name, extra) {
      var f = { source: source, step: name };
      if (extra) for (var k in extra) f[k] = extra[k];
      cap.emit('login.step', f);
    }
    return {
      step: step,
      onRequest: function (u, id) {
        if (!u || !u.path) return;
        if (waitPaths[u.path]) { step('http', waitPaths[u.path], { id: id, path: u.path }); return; }
        var m = LOGIN_PATH.exec(u.path);
        if (m) step('http', m[1], { id: id, path: u.path });
      },
      // Learn the server-given long-poll URLs from the decrypted reqqr response.
      onPlain: function (plain) {
        function scan(o, depth) {
          if (!o || typeof o !== 'object' || depth > 3) return;
          ['chk_wait_scan', 'chk_wait_cfirm'].forEach(function (k) {
            if (typeof o[k] === 'string') {
              try { waitPaths[new URL(o[k]).pathname] = k === 'chk_wait_scan' ? 'wait_scan' : 'wait_confirm'; } catch (_) { /* ignore */ }
            }
          });
          for (var key in o) if (o[key] && typeof o[key] === 'object') scan(o[key], depth + 1);
        }
        scan(plain, 0);
      }
    };
  }

  // ------------------------------------------------------------------ main

  function pageCtx() {
    try { if (root.__ZaBUNDLENAME__) return String(root.__ZaBUNDLENAME__); } catch (_) { /* ignore */ }
    try { return root.location.pathname.split('/').pop().replace(/\.html$/, '') || 'page'; } catch (_) { return 'page'; }
  }

  function mainPage() {
    var sink = root.__zalorCaptureSink;
    if (!sink || sink.enabled !== true || typeof sink.write !== 'function') return;
    if (root.__zalorCaptureActive) return;
    root.__zalorCaptureActive = true;
    var write = function (text) { sink.write(text); };
    var cap = createCapture(write, pageCtx);
    var links = { encode: new LinkIndex(2000), encryptParam: new LinkIndex(500), response: new LinkIndex(2000) };
    var subtle = null;
    try {
      var s = root.crypto && root.crypto.subtle;
      if (s) subtle = { importKey: s.importKey.bind(s), decrypt: s.decrypt.bind(s) };
    } catch (_) { /* ignore */ }
    var login = createLoginTracker(cap);
    cap.emit('capture.start', { source: 'page', mode: sink.mode, session: sink.session, href: String(root.location && root.location.href).split('?')[0], ua: root.navigator && root.navigator.userAgent, capture_version: VERSION });
    var steps = [
      ['webpack', function () { return hookWebpack(cap, links, login); }],
      ['xhr', function () { return hookXhr(cap, links, login); }],
      ['fetch', function () { return hookFetch(cap, login); }],
      ['websocket', function () { return hookWebSocket(cap, subtle); }],
      ['subtle', function () { return hookSubtle(cap); }],
      ['wasm', function () { return hookWasm(cap); }],
      ['worker', function () { return hookWorker(cap, write); }]
    ];
    steps.forEach(function (s) {
      try {
        var skipped = s[1]();
        var f = { fn: 'step:' + s[0], ok: !skipped };
        if (skipped) f.reason = String(skipped);
        cap.emit('hook.installed', f);
      } catch (e) { cap.error('install:' + s[0], e); }
    });
    try {
      root.addEventListener('pagehide', cap.flush);
      root.addEventListener('beforeunload', cap.flush);
    } catch (_) { /* ignore */ }
  }

  function mainWorker() {
    var hash = '';
    try { hash = String(root.location.hash || ''); } catch (_) { /* ignore */ }
    if (!/(?:^#|&)zalor-capture(?:&|$)/.test(hash)) return;
    if (root.__zalorCaptureActive) return;
    root.__zalorCaptureActive = true;
    var post = root.postMessage.bind(root);
    var name = 'worker';
    try { name = String(root.__ZaBUNDLENAME__ || root.location.pathname.split('/').pop().replace(/\.[0-9a-f]+\.js$|\.js$/, '')); } catch (_) { /* ignore */ }
    var cap = createCapture(function (text) { post({ __zalorCapture: text }); }, function () { return name; });
    cap.emit('capture.start', { source: 'worker', capture_version: VERSION });
    try {
      var skipped = hookWasm(cap);
      var f = { fn: 'step:wasm', ok: !skipped };
      if (skipped) f.reason = String(skipped);
      cap.emit('hook.installed', f);
    } catch (e) { cap.error('install:wasm', e); }
  }

  var internals = {
    parseWsHeader: parseWsHeader, decodeWsPayload: decodeWsPayload, splitQuery: splitQuery, parseUrl: parseUrl,
    safe: safe, describeBody: describeBody, createCapture: createCapture, hookWebpack: hookWebpack,
    createLoginTracker: createLoginTracker, LinkIndex: LinkIndex, wrapWasmExports: wrapWasmExports,
    guessWasmModule: guessWasmModule, b64: b64, unb64: unb64, hex: hex, mainPage: mainPage,
    hookWebSocket: hookWebSocket, patchSessionCipher: patchSessionCipher, createMilestones: createMilestones, keyInfo: keyInfo,
    isSyncEncoder: isSyncEncoder, findSyncEncoder: findSyncEncoder, binField: binField
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = internals;
    return;
  }
  var isWorker = typeof root.WorkerGlobalScope !== 'undefined' && root instanceof root.WorkerGlobalScope;
  if (isWorker) mainWorker(); else mainPage();
})(typeof self !== 'undefined' ? self : (typeof globalThis !== 'undefined' ? globalThis : this));
