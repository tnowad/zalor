'use strict';

// Maps CDP Network/Page events of one attached target to zalor capture
// records (the record kinds of tools/capture/README.md):
//
//   Network.requestWillBeSent(+ExtraInfo)       -> http.request, login.step
//   Network.responseReceived(+ExtraInfo),
//     loadingFinished + getResponseBody         -> http.response (body, cookies_set)
//   Network.loadingFailed                       -> http.response {error}
//   Network.webSocketCreated / handshake        -> ws.open, ws.handshake_request, ws.handshake_response
//   Network.webSocketFrameSent / Received       -> ws.send / ws.recv (raw, header, payload_text, decoded)
//   Network.webSocketClosed / FrameError        -> ws.close / ws.error
//   Page.frameNavigated (main frame)            -> page.navigate
//   Page.loadEventFired                         -> cookies.snapshot (Network.getCookies)
//
// `emit(target, kind, fields, t)` receives raw (unredacted) fields; the writer
// redacts. `cdp(sessionId, method, params)` sends a command and returns a
// promise. Everything that needs a CDP round trip is tracked so drain() can wait
// for it on exit.

const { decodeFrame } = require('./decoder');

const MAX_TEXT = 4 * 1024 * 1024;
const MAX_BYTES = 1024 * 1024;
const MAX_REQ_BYTES = 256 * 1024;
// Binary response bodies (Sync V2 batch files from transfersync.zaloapp.com)
// go to `body_bin`; the writer stores them as .bin files in raw mode and keeps
// only size and hash in redact mode.
const MAX_BIN = 64 * 1024 * 1024;

// Desktop LOGIN_PATH plus the web QR flow on id.zalo.me (prior-art.md §2.3).
const LOGIN_PATH = /\/api\/(?:login|register|v2\/login|exta|devices|session|enterprise\/login)\/([A-Za-z0-9_/-]+)/;
const ID_PATH = /^\/account\/([A-Za-z0-9_/-]+)/;
const JR_PATH = /^\/jr\/(userinfo)/;

const BODY_TYPES = new Set(['XHR', 'Fetch', 'Document', 'EventSource', 'Other', 'Preflight', 'Ping', 'Manifest', 'SignedExchange']);
// Requests made by page code. Zalo's API answers XHRs with `text/javascript`
// (web-1: 218 of 235 API responses) and Sync V2 downloads with
// `application/octet-stream`, so only media and wasm are skipped here.
const API_TYPES = new Set(['XHR', 'Fetch', 'EventSource', 'Preflight', 'Ping']);
const SKIP_API_MIME = /^image\/|^font\/|^video\/|^audio\/|wasm/i;
const SKIP_MIME = /javascript|ecmascript|css|^image\/|^font\/|^video\/|^audio\/|wasm|octet-stream/i;

// Same as the desktop hook: '+' stays '+' (Zalo's form values are base64).
function splitQuery(qs) {
  if (!qs) return [];
  return qs.split('&').filter(Boolean).map((part) => {
    const eq = part.indexOf('=');
    const k = eq < 0 ? part : part.slice(0, eq);
    const v = eq < 0 ? null : part.slice(eq + 1);
    const dec = (x) => { try { return decodeURIComponent(x); } catch (_) { return x; } };
    return [dec(k), v === null ? null : dec(v)];
  });
}

function parseUrl(url) {
  try {
    const u = new URL(url);
    return { url: u.href, host: u.host, path: u.pathname, query: splitQuery(u.search.slice(1)) };
  } catch (_) {
    return { url: String(url), host: null, path: null, query: [] };
  }
}

function describeBody(text, isBase64) {
  if (text === undefined || text === null) return null;
  if (isBase64) {
    const buf = Buffer.from(text, 'base64');
    const asText = buf.toString('utf8');
    if (!Buffer.from(asText, 'utf8').equals(buf) || /[\x00-\x08\x0e-\x1f]/.test(asText.slice(0, 4096))) {
      const cut = buf.length > MAX_REQ_BYTES;
      const bytes = { $b64: (cut ? buf.subarray(0, MAX_REQ_BYTES) : buf).toString('base64'), len: buf.length };
      if (cut) bytes.truncated = true;
      return { type: 'bytes', len: buf.length, bytes };
    }
    text = asText;
  }
  const out = { type: 'text', len: text.length, body_text: text.length > MAX_TEXT ? text.slice(0, MAX_TEXT) : text };
  if (text.length > MAX_TEXT) out.truncated = true;
  if (/^[^=&\s]+=[^&]*(?:&[^=&\s]+=[^&]*)*$/.test(text.slice(0, 4096))) out.form = splitQuery(text);
  return out;
}

// A base64 response body: JSON/text served with a binary mime type stays
// text (so it can be linked and redacted key by key); anything else is
// `body_bin`, the whole body up to MAX_BIN.
function describeResponseBytes(buf) {
  const head = buf.subarray(0, 4096).toString('utf8');
  if (buf.length && /^\s*[[{]/.test(head) && !/[\x00-\x08\x0e-\x1f\ufffd]/.test(head)) {
    const text = buf.toString('utf8');
    if (Buffer.from(text, 'utf8').equals(buf)) {
      const out = { len: text.length, body_base64: true, body_text: text.length > MAX_TEXT ? text.slice(0, MAX_TEXT) : text };
      if (text.length > MAX_TEXT) out.truncated = true;
      return out;
    }
  }
  const cut = buf.length > MAX_BIN;
  const out = { len: buf.length, body_bin: { $b64: (cut ? buf.subarray(0, MAX_BIN) : buf).toString('base64'), len: buf.length } };
  if (cut) { out.truncated = true; out.body_bin.truncated = true; }
  return out;
}

function headerValue(headers, name) {
  if (!headers) return null;
  const n = name.toLowerCase();
  for (const k of Object.keys(headers)) if (k.toLowerCase() === n) return headers[k];
  return null;
}

// One Set-Cookie line -> {cookie_name, domain, path, expires, ..., cookie}.
// The value sits under `cookie`, which redact.js treats as a secret; the name
// is kept (not under `name`, which redact.js treats as a person's name).
function parseSetCookie(line) {
  const parts = String(line).split(';').map((s) => s.trim());
  const first = parts.shift() || '';
  const eq = first.indexOf('=');
  const out = { cookie_name: eq < 0 ? first : first.slice(0, eq), cookie: eq < 0 ? '' : first.slice(eq + 1) };
  for (const p of parts) {
    const i = p.indexOf('=');
    const k = (i < 0 ? p : p.slice(0, i)).toLowerCase();
    const v = i < 0 ? true : p.slice(i + 1);
    if (k === 'domain' || k === 'path' || k === 'expires' || k === 'samesite' || k === 'max-age') out[k === 'samesite' ? 'same_site' : k.replace('-', '_')] = v;
    else if (k === 'httponly') out.http_only = true;
    else if (k === 'secure') out.secure = true;
  }
  return out;
}

function setCookiesFrom(headers) {
  const v = headerValue(headers, 'set-cookie');
  if (!v) return null;
  return String(v).split('\n').filter(Boolean).map(parseSetCookie);
}

function cookieRecord(c) {
  return {
    cookie_name: c.name, domain: c.domain, path: c.path, expires: c.expires, http_only: c.httpOnly,
    secure: c.secure, same_site: c.sameSite || null, session: c.session, cookie: c.value
  };
}

function loginStep(u) {
  if (!u || !u.path) return null;
  let m = LOGIN_PATH.exec(u.path);
  if (m) return m[1];
  if (/^id\.zalo\.me$/i.test(u.host || '')) {
    m = ID_PATH.exec(u.path);
    if (m) return m[1];
  }
  m = JR_PATH.exec(u.path);
  return m ? m[1] : null;
}

function createMapper({ emit, cdp, allBodies = false, now = Date.now } = {}) {
  const requests = new Map(); // key -> request state
  const sockets = new Map(); // key -> socket state
  const inflight = new Set();
  const counters = new Map(); // target key -> {sock}
  const clock = new Map(); // target key -> wall-minus-monotonic offset (s)

  function track(p) {
    inflight.add(p);
    p.finally(() => inflight.delete(p));
    return p;
  }

  function key(target, id) { return `${target.key}|${id}`; }

  // Document and worker-script request ids are 32-hex loader ids, which
  // to_fixtures' scan flags (digit runs look like phone numbers). Short,
  // stable aliases instead.
  const aliases = new Map();
  function alias(requestId) {
    const rid = String(requestId);
    if (!/^[0-9A-Fa-f]{32}$/.test(rid)) return rid;
    if (!aliases.has(rid)) aliases.set(rid, 'L' + (aliases.size + 1));
    return aliases.get(rid);
  }

  function wallMs(target, params) {
    if (typeof params.wallTime === 'number' && typeof params.timestamp === 'number') {
      clock.set(target.key, params.wallTime - params.timestamp);
      return params.wallTime * 1000;
    }
    const off = clock.get(target.key);
    if (off !== undefined && typeof params.timestamp === 'number') return (params.timestamp + off) * 1000;
    return now();
  }

  function skipUrl(url) { return !/^(?:https?|wss?):/i.test(String(url || '')); }

  // ------------------------------------------------------------------ HTTP

  function onRequest(target, p) {
    const req = p.request || {};
    if (skipUrl(req.url)) return;
    const k = key(target, p.requestId);
    let st = requests.get(k);
    const t = wallMs(target, p);
    if (st && p.redirectResponse) {
      // The previous hop ends here.
      emitResponse(target, st, p.redirectResponse, t, { redirect_to: req.url });
      st.hop++;
    } else if (!st) {
      st = { requestId: p.requestId, hop: 0 };
      requests.set(k, st);
    }
    st.id = st.hop ? `${alias(p.requestId)}.r${st.hop}` : alias(p.requestId);
    st.t0 = t;
    st.ts0 = p.timestamp;
    st.type = p.type || null;
    st.url = req.url;
    st.response = null;
    st.extra = null;
    st.done = false;
    st.target = target;
    const u = parseUrl(req.url);
    const fields = {
      via: 'cdp', id: st.id, method: req.method, url: u.url, host: u.host, path: u.path, query: u.query,
      headers: Object.assign({}, req.headers || {}), body: null, resource_type: p.type || null,
      initiator: p.initiator ? p.initiator.type : null, document_url: p.documentURL || null
    };
    if (req.hasPostData) {
      if (typeof req.postData === 'string') {
        fields.body = describeBody(req.postData, false);
      } else if (Array.isArray(req.postDataEntries) && req.postDataEntries.every((e) => typeof e.bytes === 'string')) {
        fields.body = describeBody(Buffer.concat(req.postDataEntries.map((e) => Buffer.from(e.bytes, 'base64'))).toString('base64'), true);
      }
    }
    const step = loginStep(u);
    const finish = () => {
      const pendingExtra = st.pendingRequestExtra;
      if (pendingExtra) mergeRequestExtra(fields, pendingExtra);
      st.requestFields = fields;
      emit(target, 'http.request', fields, t);
      if (step) emit(target, 'login.step', { via: 'cdp', step_source: 'http', step, id: st.id, path: u.path }, t);
    };
    if (req.hasPostData && !fields.body && cdp) {
      track(cdp(target.sessionId, 'Network.getRequestPostData', { requestId: p.requestId })
        .then((r) => { fields.body = describeBody(r.postData, !!r.base64Encoded); },
          (e) => { fields.body = { type: 'unavailable', error: String(e && e.message) }; })
        .then(finish));
    } else {
      finish();
    }
  }

  function mergeRequestExtra(fields, p) {
    if (p.headers) fields.headers = Object.assign({}, p.headers);
    if (Array.isArray(p.associatedCookies)) {
      fields.cookies_sent = p.associatedCookies
        .filter((a) => !a.blockedReasons || !a.blockedReasons.length)
        .map((a) => cookieRecord(a.cookie || {}));
    }
  }

  function onRequestExtra(target, p) {
    const st = requests.get(key(target, p.requestId));
    if (!st) {
      requests.set(key(target, p.requestId), { requestId: p.requestId, hop: 0, pendingRequestExtra: p, orphan: true });
      return;
    }
    if (!st.requestFields) { st.pendingRequestExtra = p; return; }
    // The writer holds records for a moment before writing them (to link
    // them); it marks written ones with a non-enumerable __written.
    if (!st.requestFields.__written) { mergeRequestExtra(st.requestFields, p); return; }
    const extra = { via: 'cdp', id: st.id };
    mergeRequestExtra(extra, p);
    emit(target, 'http.request_extra', extra, now());
  }

  function onResponse(target, p) {
    const st = requests.get(key(target, p.requestId));
    if (!st || !st.id) return;
    st.response = p.response;
    st.responseType = p.type;
  }

  function onResponseExtra(target, p) {
    const k = key(target, p.requestId);
    let st = requests.get(k);
    if (!st) { st = { requestId: p.requestId, hop: 0, orphan: true }; requests.set(k, st); }
    st.extra = p;
  }

  function emitResponse(target, st, response, t, more) {
    const r = response || {};
    const fields = {
      via: 'cdp', id: st.id, status: r.status, status_text: r.statusText, duration_ms: st.t0 ? Math.round(t - st.t0) : null,
      response_url: r.url || null, content_type: headerValue(r.headers, 'content-type'), mime: r.mimeType || null,
      headers: Object.assign({}, r.headers || {}), from_cache: !!(r.fromDiskCache || r.fromPrefetchCache),
      from_service_worker: !!r.fromServiceWorker, protocol: r.protocol || null
    };
    if (st.extra && st.extra.headers) {
      fields.headers = Object.assign({}, st.extra.headers);
      if (st.extra.statusCode) fields.status = st.extra.statusCode;
    }
    const cookies = setCookiesFrom(fields.headers);
    if (cookies) fields.cookies_set = cookies;
    if (st.extra && Array.isArray(st.extra.blockedCookies) && st.extra.blockedCookies.length) {
      fields.cookies_blocked = st.extra.blockedCookies.map((b) => ({ reasons: b.blockedReasons, cookie: b.cookieLine }));
    }
    Object.assign(fields, more || {});
    st.extra = null;
    emit(target, 'http.response', fields, t);
    return fields;
  }

  function wantsBody(st) {
    if (allBodies) return true;
    const type = st.type || 'Other';
    if (!BODY_TYPES.has(type)) return false;
    const mime = (st.response && st.response.mimeType) || '';
    if (API_TYPES.has(type)) return !SKIP_API_MIME.test(mime);
    return !SKIP_MIME.test(mime);
  }

  function onFinished(target, p) {
    const k = key(target, p.requestId);
    const st = requests.get(k);
    if (!st || !st.id || st.done) return;
    st.done = true;
    const t = wallMs(target, p);
    const more = { encoded_len: p.encodedDataLength };
    if (!wantsBody(st) || !cdp) {
      more.body = 'skipped';
      emitResponse(target, st, st.response, t, more);
      requests.delete(k);
      return;
    }
    track(cdp(target.sessionId, 'Network.getResponseBody', { requestId: p.requestId }).then((r) => {
      if (r.base64Encoded) {
        Object.assign(more, describeResponseBytes(Buffer.from(r.body || '', 'base64')));
      } else {
        const txt = r.body || '';
        more.len = txt.length;
        more.body_text = txt.length > MAX_TEXT ? txt.slice(0, MAX_TEXT) : txt;
        if (txt.length > MAX_TEXT) more.truncated = true;
      }
    }, (e) => { more.body_error = String((e && e.message) || e); }).then(() => {
      emitResponse(target, st, st.response, t, more);
      requests.delete(k);
    }));
  }

  function onFailed(target, p) {
    const k = key(target, p.requestId);
    const st = requests.get(k);
    if (!st || !st.id) return;
    st.done = true;
    emitResponse(target, st, st.response, wallMs(target, p), {
      error: p.errorText, canceled: !!p.canceled, blocked_reason: p.blockedReason || null
    });
    requests.delete(k);
  }

  // ------------------------------------------------------------- websocket

  function sockState(target, requestId, create) {
    const k = key(target, requestId);
    let s = sockets.get(k);
    if (!s && create) {
      const c = counters.get(target.key) || { sock: 0 };
      counters.set(target.key, c);
      s = { sock: 's' + (++c.sock), frames: 0, state: { key: null }, url: null };
      sockets.set(k, s);
    }
    return s;
  }

  function onWsCreated(target, p) {
    const s = sockState(target, p.requestId, true);
    s.url = p.url;
    emit(target, 'ws.open', { via: 'cdp', sock: s.sock, url: p.url, initiator: p.initiator ? p.initiator.type : null }, now());
  }

  function onWsHandshakeRequest(target, p) {
    const s = sockState(target, p.requestId, true);
    emit(target, 'ws.handshake_request', { via: 'cdp', sock: s.sock, headers: Object.assign({}, (p.request && p.request.headers) || {}) }, wallMs(target, p));
  }

  function onWsHandshakeResponse(target, p) {
    const s = sockState(target, p.requestId, true);
    const r = p.response || {};
    const fields = { via: 'cdp', sock: s.sock, status: r.status, status_text: r.statusText, headers: Object.assign({}, r.headers || {}) };
    const cookies = setCookiesFrom(r.headers);
    if (cookies) fields.cookies_set = cookies;
    emit(target, 'ws.handshake_response', fields, wallMs(target, p));
  }

  function onWsFrame(target, p, dir) {
    const s = sockState(target, p.requestId, true);
    const r = p.response || {};
    const t = wallMs(target, p);
    const fields = { via: 'cdp', sock: s.sock, dir, frame: ++s.frames, opcode: r.opcode };
    if (r.opcode === 2) {
      const buf = Buffer.from(r.payloadData || '', 'base64');
      const cut = buf.length > MAX_BYTES;
      fields.len = buf.length;
      fields.raw = { $b64: (cut ? buf.subarray(0, MAX_BYTES) : buf).toString('base64'), len: buf.length };
      if (cut) fields.raw.truncated = true;
      let d;
      try { d = decodeFrame(buf, s.state, dir); } catch (e) { d = { header: null, payload_text: null, decoded: { ok: false, stage: 'exception', error: String(e.message) } }; }
      fields.header = d.header;
      fields.payload_text = d.payload_text;
      if (d.decoded) fields.decoded = d.decoded;
    } else {
      fields.len = typeof r.payloadData === 'string' ? r.payloadData.length : 0;
      fields.payload_text = r.payloadData;
    }
    emit(target, dir === 'in' ? 'ws.recv' : 'ws.send', fields, t);
  }

  function onWsClosed(target, p) {
    const s = sockState(target, p.requestId, false);
    if (!s) return;
    emit(target, 'ws.close', { via: 'cdp', sock: s.sock, frames: s.frames }, wallMs(target, p));
    sockets.delete(key(target, p.requestId));
  }

  function onWsError(target, p) {
    const s = sockState(target, p.requestId, true);
    emit(target, 'ws.error', { via: 'cdp', sock: s.sock, error: p.errorMessage }, wallMs(target, p));
  }

  // ------------------------------------------------------------------ page

  function onNavigated(target, p) {
    const f = p.frame || {};
    if (f.parentId) return;
    target.url = f.url;
    emit(target, 'page.navigate', { via: 'cdp', url: f.url }, now());
  }

  function onLoad(target) {
    if (!cdp || !target.url || skipUrl(target.url)) return;
    const url = target.url;
    track(cdp(target.sessionId, 'Network.getCookies', { urls: [url] }).then((r) => {
      emit(target, 'cookies.snapshot', { via: 'cdp', url, cookies: (r.cookies || []).map(cookieRecord) }, now());
    }, () => {}));
  }

  const HANDLERS = {
    'Network.requestWillBeSent': onRequest,
    'Network.requestWillBeSentExtraInfo': onRequestExtra,
    'Network.responseReceived': onResponse,
    'Network.responseReceivedExtraInfo': onResponseExtra,
    'Network.loadingFinished': onFinished,
    'Network.loadingFailed': onFailed,
    'Network.webSocketCreated': onWsCreated,
    'Network.webSocketWillSendHandshakeRequest': onWsHandshakeRequest,
    'Network.webSocketHandshakeResponseReceived': onWsHandshakeResponse,
    'Network.webSocketFrameSent': (t, p) => onWsFrame(t, p, 'out'),
    'Network.webSocketFrameReceived': (t, p) => onWsFrame(t, p, 'in'),
    'Network.webSocketClosed': onWsClosed,
    'Network.webSocketFrameError': onWsError,
    'Page.frameNavigated': onNavigated,
    'Page.loadEventFired': onLoad
  };

  function handle(target, method, params) {
    const h = HANDLERS[method];
    if (!h) return false;
    h(target, params || {});
    return true;
  }

  // Wait for outstanding body/post-data fetches, then emit what is left:
  // requests that never finished (long polls) get an incomplete response.
  async function drain(timeoutMs = 2000) {
    const deadline = Date.now() + timeoutMs;
    while (inflight.size && Date.now() < deadline) {
      await Promise.race([Promise.allSettled([...inflight]), new Promise((r) => setTimeout(r, Math.max(10, deadline - Date.now())))]);
    }
    for (const [k, st] of requests) {
      if (!st.id || st.done || !st.requestFields) continue;
      st.done = true;
      emitResponse(st.target || { key: k.split('|')[0] }, st, st.response, now(), { incomplete: true });
    }
  }

  return { handle, drain, inflightCount: () => inflight.size, HANDLERS };
}

module.exports = { createMapper, parseSetCookie, describeBody, describeResponseBytes, splitQuery, parseUrl, loginStep, cookieRecord, MAX_BIN };
