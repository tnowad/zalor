'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const zlib = require('zlib');
const { createMapper, parseSetCookie, loginStep, parseUrl, describeBody } = require('../lib/cdp-map');
const { frame, gcm, WS_KEY } = require('./helpers/server');

const T = { key: 'S1', sessionId: 'S1', type: 'page', shortId: 'abcd1234', url: 'https://chat.zalo.me/' };

function harness({ bodies = {}, postData = {}, cookies = [] } = {}) {
  const out = [];
  const calls = [];
  const cdp = async (sessionId, method, params) => {
    calls.push([sessionId, method, params]);
    if (method === 'Network.getResponseBody') {
      const b = bodies[params.requestId];
      if (!b) throw new Error('No resource with given identifier found');
      return b;
    }
    if (method === 'Network.getRequestPostData') return postData[params.requestId];
    if (method === 'Network.getCookies') return { cookies };
    throw new Error('unexpected ' + method);
  };
  const m = createMapper({ emit: (target, kind, fields, t) => out.push({ target, kind, fields, t }), cdp, now: () => 1000 });
  const ev = (method, params) => m.handle(T, method, params);
  const kinds = () => out.map((r) => r.kind);
  const of = (kind) => out.filter((r) => r.kind === kind).map((r) => r.fields);
  return { m, ev, out, calls, kinds, of };
}

const tick = () => new Promise((r) => setImmediate(r));

test('XHR with form body, ExtraInfo headers, Set-Cookie and JSON body', async () => {
  const h = harness({ bodies: { '9.1': { body: '{"error_code":0,"data":"CIPHER=="}', base64Encoded: false } } });
  h.ev('Network.requestWillBeSent', {
    requestId: '9.1', type: 'XHR', timestamp: 100, wallTime: 1700000000,
    request: { url: 'https://tt-chat2-wpa.chat.zalo.me/api/message/sms?zpw_ver=669&zpw_type=30', method: 'POST', headers: { 'Content-Type': 'application/x-www-form-urlencoded' }, hasPostData: true, postData: 'params=AB%2BC%2F%3D' },
    initiator: { type: 'script' }
  });
  h.ev('Network.requestWillBeSentExtraInfo', { requestId: '9.1', headers: { Cookie: 'zpw_sek=SEK', 'Content-Type': 'application/x-www-form-urlencoded' }, associatedCookies: [{ blockedReasons: [], cookie: { name: 'zpw_sek', value: 'SEK', domain: '.zalo.me', path: '/', httpOnly: true, secure: true, session: false, expires: 1 } }] });
  h.ev('Network.responseReceived', { requestId: '9.1', type: 'XHR', timestamp: 100.25, response: { url: 'https://x/', status: 200, statusText: 'OK', mimeType: 'application/json', headers: { 'content-type': 'application/json' } } });
  h.ev('Network.responseReceivedExtraInfo', { requestId: '9.1', statusCode: 200, headers: { 'content-type': 'application/json', 'set-cookie': 'zpw_enk=ENK; Path=/; Secure; HttpOnly\nzlang=vn; Domain=.zalo.me; SameSite=None' } });
  h.ev('Network.loadingFinished', { requestId: '9.1', timestamp: 100.5, encodedDataLength: 40 });
  await h.m.drain(500);

  assert.deepEqual(h.kinds(), ['http.request', 'http.response']);
  const [req] = h.of('http.request');
  assert.equal(req.id, '9.1');
  assert.equal(req.via, 'cdp');
  assert.equal(req.path, '/api/message/sms');
  assert.deepEqual(req.query, [['zpw_ver', '669'], ['zpw_type', '30']]);
  assert.deepEqual(req.body.form, [['params', 'AB+C/=']]);
  assert.equal(req.headers.Cookie, 'zpw_sek=SEK', 'ExtraInfo headers merged before the record is written');
  assert.deepEqual(req.cookies_sent.map((c) => [c.cookie_name, c.cookie]), [['zpw_sek', 'SEK']]);
  assert.equal(h.out[0].t, 1700000000 * 1000);
  const [res] = h.of('http.response');
  assert.equal(res.status, 200);
  assert.equal(res.body_text, '{"error_code":0,"data":"CIPHER=="}');
  assert.equal(res.duration_ms, 500);
  assert.equal(h.out[1].t, 1700000000500);
  assert.deepEqual(res.cookies_set.map((c) => [c.cookie_name, c.cookie, c.http_only || false, c.domain || null]), [['zpw_enk', 'ENK', true, null], ['zlang', 'vn', false, '.zalo.me']]);
});

test('late ExtraInfo after the request was written becomes http.request_extra', () => {
  const h = harness();
  h.ev('Network.requestWillBeSent', { requestId: '1', type: 'XHR', request: { url: 'https://a/x', method: 'GET', headers: {} } });
  Object.defineProperty(h.of('http.request')[0], '__written', { value: true });
  h.ev('Network.requestWillBeSentExtraInfo', { requestId: '1', headers: { Cookie: 'a=b' } });
  assert.deepEqual(h.kinds(), ['http.request', 'http.request_extra']);
  assert.equal(h.of('http.request_extra')[0].headers.Cookie, 'a=b');
});

test('post data fetched with getRequestPostData when not inline', async () => {
  const h = harness({ postData: { '2': { postData: Buffer.from([0, 1, 2, 255]).toString('base64'), base64Encoded: true } } });
  h.ev('Network.requestWillBeSent', { requestId: '2', type: 'Fetch', request: { url: 'https://a/up', method: 'POST', headers: {}, hasPostData: true } });
  await h.m.drain(500);
  const [req] = h.of('http.request');
  assert.equal(req.body.type, 'bytes');
  assert.equal(req.body.bytes.$b64, 'AAEC/w==');
});

test('redirect hops get their own ids; failures and unfinished requests still get a response', async () => {
  const h = harness({ bodies: { '3': { body: 'ok', base64Encoded: false } } });
  h.ev('Network.requestWillBeSent', { requestId: '3', type: 'Document', request: { url: 'https://id.zalo.me/account/checksession', method: 'GET', headers: {} } });
  h.ev('Network.responseReceivedExtraInfo', { requestId: '3', statusCode: 302, headers: { location: 'https://chat.zalo.me/', 'set-cookie': 'zpsid=Z; Path=/' } });
  h.ev('Network.requestWillBeSent', { requestId: '3', type: 'Document', redirectResponse: { status: 302, headers: { location: 'https://chat.zalo.me/' } }, request: { url: 'https://chat.zalo.me/', method: 'GET', headers: {} } });
  h.ev('Network.responseReceived', { requestId: '3', type: 'Document', response: { status: 200, mimeType: 'text/html', headers: {} } });
  h.ev('Network.loadingFinished', { requestId: '3' });
  h.ev('Network.requestWillBeSent', { requestId: '4', type: 'XHR', request: { url: 'https://a/fail', method: 'GET', headers: {} } });
  h.ev('Network.loadingFailed', { requestId: '4', errorText: 'net::ERR_ABORTED', canceled: true });
  h.ev('Network.requestWillBeSent', { requestId: '5', type: 'XHR', request: { url: 'https://id.zalo.me/account/authen/qr/waiting-scan', method: 'POST', headers: {}, hasPostData: true, postData: 'code=1' } });
  await h.m.drain(500);

  const reqs = h.of('http.request').map((r) => r.id);
  const resps = h.of('http.response');
  assert.deepEqual(reqs, ['3', '3.r1', '4', '5']);
  assert.deepEqual(resps.map((r) => [r.id, r.status]), [['3', 302], ['4', undefined], ['3.r1', 200], ['5', undefined]]);
  assert.equal(resps[0].redirect_to, 'https://chat.zalo.me/');
  assert.equal(resps[0].cookies_set[0].cookie_name, 'zpsid');
  assert.equal(resps[1].error, 'net::ERR_ABORTED');
  assert.equal(resps[3].incomplete, true);
  assert.deepEqual(h.of('login.step').map((s) => s.step), ['checksession', 'authen/qr/waiting-scan']);
});

test('bodies of scripts and images are skipped, data: URLs ignored', async () => {
  const h = harness();
  h.ev('Network.requestWillBeSent', { requestId: '6', type: 'Script', request: { url: 'https://stc-zlogin.zdn.vn/main-1.2.js', method: 'GET', headers: {} } });
  h.ev('Network.responseReceived', { requestId: '6', type: 'Script', response: { status: 200, mimeType: 'application/javascript', headers: {} } });
  h.ev('Network.loadingFinished', { requestId: '6', encodedDataLength: 1234 });
  h.ev('Network.requestWillBeSent', { requestId: '7', type: 'Image', request: { url: 'data:image/png;base64,AAAA', method: 'GET', headers: {} } });
  await h.m.drain(100);
  assert.deepEqual(h.kinds(), ['http.request', 'http.response']);
  assert.equal(h.of('http.response')[0].body, 'skipped');
  assert.equal(h.of('http.response')[0].encoded_len, 1234);
  assert.equal(h.calls.length, 0);
});

test('binary body becomes body_bin {$b64,len}', async () => {
  const h = harness({ bodies: { '8': { body: Buffer.from([1, 2, 3]).toString('base64'), base64Encoded: true } } });
  h.ev('Network.requestWillBeSent', { requestId: '8', type: 'XHR', request: { url: 'https://a/bin', method: 'GET', headers: {} } });
  h.ev('Network.responseReceived', { requestId: '8', type: 'XHR', response: { status: 200, mimeType: 'application/x-protobuf', headers: {} } });
  h.ev('Network.loadingFinished', { requestId: '8' });
  await h.m.drain(500);
  const r = h.of('http.response')[0];
  assert.deepEqual(r.body_bin, { $b64: 'AQID', len: 3 });
  assert.equal(r.len, 3);
  assert.equal(r.bytes, undefined);
});

test('Sync V2 download (octet-stream Fetch) is fetched whole, past the old 1 MB cap', async () => {
  const big = Buffer.alloc(3 * 1024 * 1024 + 5, 7);
  big[0] = 0; // not text
  const h = harness({ bodies: { '20': { body: big.toString('base64'), base64Encoded: true } } });
  const url = 'https://transfersync.zaloapp.com/api/' + 'T'.repeat(40) + '/download';
  h.ev('Network.requestWillBeSent', { requestId: '20', type: 'Fetch', request: { url, method: 'GET', headers: {} } });
  h.ev('Network.responseReceived', { requestId: '20', type: 'Fetch', response: { status: 200, mimeType: 'application/octet-stream', headers: {} } });
  h.ev('Network.loadingFinished', { requestId: '20' });
  await h.m.drain(500);
  const r = h.of('http.response')[0];
  assert.equal(r.body_bin.len, big.length);
  assert.equal(Buffer.from(r.body_bin.$b64, 'base64').length, big.length);
  assert.equal(r.truncated, undefined);
});

test('API responses served as text/javascript (Zalo XHR) get their body by default', async () => {
  const h = harness({ bodies: { '21': { body: '{"error_code":0,"data":"CIPHER=="}', base64Encoded: false } } });
  h.ev('Network.requestWillBeSent', { requestId: '21', type: 'XHR', request: { url: 'https://tt-chat1-wpa.chat.zalo.me/api/social/friend/getprofiles/v2', method: 'POST', headers: {} } });
  h.ev('Network.responseReceived', { requestId: '21', type: 'XHR', response: { status: 200, mimeType: 'text/javascript', headers: {} } });
  h.ev('Network.loadingFinished', { requestId: '21' });
  // Scripts are still skipped.
  h.ev('Network.requestWillBeSent', { requestId: '22', type: 'Script', request: { url: 'https://stc/x.js', method: 'GET', headers: {} } });
  h.ev('Network.responseReceived', { requestId: '22', type: 'Script', response: { status: 200, mimeType: 'text/javascript', headers: {} } });
  h.ev('Network.loadingFinished', { requestId: '22' });
  // Images fetched by XHR too.
  h.ev('Network.requestWillBeSent', { requestId: '23', type: 'XHR', request: { url: 'https://s120-ava-talk.zadn.vn/a.jpg', method: 'GET', headers: {} } });
  h.ev('Network.responseReceived', { requestId: '23', type: 'XHR', response: { status: 200, mimeType: 'image/jpeg', headers: {} } });
  h.ev('Network.loadingFinished', { requestId: '23' });
  await h.m.drain(500);
  const byId = Object.fromEntries(h.of('http.response').map((r) => [r.id, r]));
  const [api, script, img] = [byId['21'], byId['22'], byId['23']];
  assert.equal(api.body_text, '{"error_code":0,"data":"CIPHER=="}');
  assert.equal(script.body, 'skipped');
  assert.equal(img.body, 'skipped');
});

test('a JSON body that CDP returns base64-encoded stays text; --all-bodies stores images as body_bin', async () => {
  const json = Buffer.from('{"error_code":0,"data":"X"}').toString('base64');
  const png = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0, 1, 2]).toString('base64');
  const out = [];
  const bodies = { '30': { body: json, base64Encoded: true }, '31': { body: png, base64Encoded: true } };
  const cdp = async (sid, method, params) => bodies[params.requestId];
  const m = createMapper({ emit: (t, kind, fields) => out.push({ kind, fields }), cdp, allBodies: true, now: () => 1 });
  m.handle(T, 'Network.requestWillBeSent', { requestId: '30', type: 'Fetch', request: { url: 'https://a/j', method: 'GET', headers: {} } });
  m.handle(T, 'Network.responseReceived', { requestId: '30', type: 'Fetch', response: { status: 200, mimeType: 'application/octet-stream', headers: {} } });
  m.handle(T, 'Network.loadingFinished', { requestId: '30' });
  m.handle(T, 'Network.requestWillBeSent', { requestId: '31', type: 'Image', request: { url: 'https://a/i.png', method: 'GET', headers: {} } });
  m.handle(T, 'Network.responseReceived', { requestId: '31', type: 'Image', response: { status: 200, mimeType: 'image/png', headers: {} } });
  m.handle(T, 'Network.loadingFinished', { requestId: '31' });
  await m.drain(500);
  const [j, i] = out.filter((r) => r.kind === 'http.response').map((r) => r.fields);
  assert.equal(j.body_text, '{"error_code":0,"data":"X"}');
  assert.equal(j.body_base64, true);
  assert.deepEqual(i.body_bin, { $b64: png, len: 7 });
});

test('websocket: open, handshake, AUTHEN, encrypted frames decoded, close', () => {
  const h = harness();
  const b64 = (buf) => Buffer.from(buf).toString('base64');
  h.ev('Network.webSocketCreated', { requestId: 'w1', url: 'wss://ws2-msg.chat.zalo.me/?zpw_ver=669&zpw_type=30&t=1', initiator: { type: 'script' } });
  h.ev('Network.webSocketWillSendHandshakeRequest', { requestId: 'w1', timestamp: 5, wallTime: 1700000000, request: { headers: { Cookie: 'zpw_sek=SEK' } } });
  h.ev('Network.webSocketHandshakeResponseReceived', { requestId: 'w1', timestamp: 5.1, response: { status: 101, statusText: 'Switching Protocols', headers: { 'Sec-WebSocket-Accept': 'x' } } });
  h.ev('Network.webSocketFrameReceived', { requestId: 'w1', timestamp: 5.2, response: { opcode: 2, mask: false, payloadData: b64(frame(1, 1, { error_code: 0, key: WS_KEY, encrypt: 0, data: {} })) } });
  h.ev('Network.webSocketFrameSent', { requestId: 'w1', timestamp: 5.3, response: { opcode: 2, mask: true, payloadData: b64(frame(2, 1, { eventId: 7 })) } });
  const inner = JSON.stringify({ data: { msgs: [{ content: 'hello' }] } });
  h.ev('Network.webSocketFrameReceived', { requestId: 'w1', timestamp: 5.4, response: { opcode: 2, mask: false, payloadData: b64(frame(501, 0, { error_code: 0, encrypt: 2, data: gcm(zlib.deflateSync(inner)) })) } });
  h.ev('Network.webSocketFrameReceived', { requestId: 'w1', timestamp: 5.5, response: { opcode: 1, mask: false, payloadData: '{"hello":1}' } });
  h.ev('Network.webSocketClosed', { requestId: 'w1', timestamp: 6 });

  assert.deepEqual(h.kinds(), ['ws.open', 'ws.handshake_request', 'ws.handshake_response', 'ws.recv', 'ws.send', 'ws.recv', 'ws.recv', 'ws.close']);
  const recv = h.of('ws.recv');
  assert.equal(recv[0].sock, 's1');
  assert.deepEqual(recv[0].header, { version: 1, cmd: 1, subCmd: 1 });
  assert.equal(recv[0].decoded.has_key, true);
  assert.equal(recv[0].raw.len, recv[0].len);
  assert.deepEqual([recv[1].frame, recv[1].header.cmd, recv[1].decoded.ok, recv[1].decoded.stage, recv[1].decoded.codec, recv[1].decoded.decoded_text], [3, 501, true, 'decoded', 'deflate', inner]);
  assert.equal(recv[2].opcode, 1);
  assert.equal(recv[2].payload_text, '{"hello":1}');
  const [send] = h.of('ws.send');
  assert.deepEqual([send.dir, send.header.cmd, send.payload_text, send.decoded], ['out', 2, '{"eventId":7}', undefined]);
  assert.equal(h.out[3].t, 1700000000200);
  assert.equal(h.of('ws.handshake_request')[0].headers.Cookie, 'zpw_sek=SEK');
  assert.equal(h.of('ws.close')[0].frames, 4);
});

test('page navigation and cookie snapshot', async () => {
  const target = Object.assign({}, T, { key: 'S2', url: 'about:blank' });
  const out = [];
  const m = createMapper({ emit: (t, kind, fields) => out.push({ kind, fields }), cdp: async () => ({ cookies: [{ name: 'zpw_sek', value: 'SEK', domain: '.chat.zalo.me', path: '/', httpOnly: true, secure: true, sameSite: 'None', session: false, expires: 2 }] }) });
  m.handle(target, 'Page.frameNavigated', { frame: { id: 'f', url: 'https://chat.zalo.me/' } });
  m.handle(target, 'Page.frameNavigated', { frame: { id: 'g', parentId: 'f', url: 'https://ads.example/' } });
  m.handle(target, 'Page.loadEventFired', { timestamp: 1 });
  await m.drain(500);
  assert.equal(target.url, 'https://chat.zalo.me/');
  assert.deepEqual(out.map((r) => r.kind), ['page.navigate', 'cookies.snapshot']);
  assert.deepEqual(out[1].fields.cookies[0], { cookie_name: 'zpw_sek', domain: '.chat.zalo.me', path: '/', expires: 2, http_only: true, secure: true, same_site: 'None', session: false, cookie: 'SEK' });
});

test('helpers', () => {
  assert.deepEqual(parseSetCookie('a=b=c; Max-Age=10; secure'), { cookie_name: 'a', cookie: 'b=c', max_age: '10', secure: true });
  assert.equal(loginStep(parseUrl('https://wpa.chat.zalo.me/api/login/getServerInfo?a=1')), 'getServerInfo');
  assert.equal(loginStep(parseUrl('https://id.zalo.me/account/authen/qr/generate')), 'authen/qr/generate');
  assert.equal(loginStep(parseUrl('https://jr.chat.zalo.me/jr/userinfo')), 'userinfo');
  assert.equal(loginStep(parseUrl('https://chat.zalo.me/account/x')), null);
  assert.equal(describeBody('{"a":1}', false).form, undefined);
  assert.deepEqual(describeBody('a=1&b=%2B', false).form, [['a', '1'], ['b', '+']]);
});
