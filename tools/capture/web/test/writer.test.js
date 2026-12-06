'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { openSession, createWriter } = require('../lib/writer');

const dirs = [];
function tmp() { const d = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-web-writer-')); dirs.push(d); return d; }
test.after(() => { for (const d of dirs) fs.rmSync(d, { recursive: true, force: true }); });
function read(file) { return fs.readFileSync(file, 'utf8').trim().split('\n').map((l) => JSON.parse(l)); }

const PAGE = { key: 'S1', sessionId: 'S1', type: 'page', shortId: 'aaaa1111', url: 'https://chat.zalo.me/' };
const WORKER = { key: 'S2', sessionId: 'S2', type: 'worker', shortId: 'bbbb2222', url: 'https://chat.zalo.me/w.js' };

test('session layout: 0700 dirs, 0600 files, meta.json with source web, salt in redact mode', () => {
  const base = tmp();
  const s = openSession({ session: 'my session', mode: 'redact', baseDir: base, env: {} });
  assert.equal(s.session, 'my-session');
  assert.equal(fs.statSync(s.sessionDir).mode & 0o777, 0o700);
  const meta = JSON.parse(fs.readFileSync(path.join(s.sessionDir, 'meta.json'), 'utf8'));
  assert.deepEqual([meta.mode, meta.source, meta.schema], ['redact', 'web', 1]);
  assert.equal(fs.statSync(path.join(s.sessionDir, 'salt')).mode & 0o777, 0o600);
  assert.ok(s.salt.length >= 16);
  assert.throws(() => openSession({ session: 'my session', mode: 'raw', baseDir: base, env: {} }), /redact mode/);
  const w = createWriter({ sessionDir: s.sessionDir, mode: 'redact', salt: s.salt, delayMs: 0 });
  w.add(PAGE, 'capture.start', { via: 'launcher', mode: 'redact' });
  w.close();
  const file = path.join(s.sessionDir, 'page-aaaa1111.jsonl');
  assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  const [ev] = read(file);
  assert.deepEqual([ev.v, ev.seq, ev.kind, ev.source, ev.ctx, ev.target.type, ev.target.id], [1, 1, 'capture.start', 'web', 'page:chat.zalo.me', 'page', 'aaaa1111']);
});

test('links plaintext events to CDP requests and responses, whichever arrives first', () => {
  const base = tmp();
  const s = openSession({ session: 'links', mode: 'raw', baseDir: base, env: {} });
  let clock = 0;
  const w = createWriter({ sessionDir: s.sessionDir, mode: 'raw', salt: null, delayMs: 1000, now: () => clock });
  // CDP request first, the hook's encode_aes event a moment later.
  w.add(PAGE, 'http.request', { via: 'cdp', id: '1.1', path: '/api/message/sms', query: [['zpw_type', '30']], body: { form: [['params', 'CIPH+ER/=']] } }, 10);
  w.addHookEvent(PAGE, { v: 1, t: 9, seq: 4, kind: 'session.encode_aes', plain: '{"toid":"1"}', cipher: 'CIPH+ER/=', key: 'K' });
  w.addHookEvent(PAGE, { v: 1, t: 8, seq: 5, kind: 'api.encrypt_param', api_name: 'getlogininfo', plain: {}, sent: { params: 'EPARAMS' } });
  w.add(PAGE, 'http.request', { via: 'cdp', id: '1.2', path: '/api/login/getLoginInfo', query: [['params', 'EPARAMS']] }, 11);
  // Hook decode before the CDP response with the body.
  w.addHookEvent(PAGE, { v: 1, t: 20, seq: 6, kind: 'session.decode_aes', cipher: 'RESPCIPHER', plain: '{}', key: 'K' });
  w.add(PAGE, 'http.response', { via: 'cdp', id: '1.1', status: 200, body_text: '{"error_code":0,"data":"RESPCIPHER"}' }, 21);
  // Other targets have their own seq space and links.
  w.add(WORKER, 'http.request', { via: 'cdp', id: '2.1', query: [['params', 'CIPH+ER/=']] }, 12);
  clock = 999;
  assert.equal(w.tick(false), 0);
  clock = 5000;
  assert.equal(w.tick(false), 7);
  w.close();
  const page = read(path.join(s.sessionDir, 'page-aaaa1111.jsonl'));
  const bySeq = Object.fromEntries(page.map((e) => [e.seq, e]));
  const req1 = page.find((e) => e.id === '1.1' && e.kind === 'http.request');
  assert.equal(bySeq[req1.plain_seq].kind, 'session.encode_aes');
  const req2 = page.find((e) => e.id === '1.2');
  assert.equal(bySeq[req2.encrypt_param_seq].kind, 'api.encrypt_param');
  const dec = page.find((e) => e.kind === 'session.decode_aes');
  assert.equal(dec.response_id, '1.1');
  assert.equal(dec.hseq, 6);
  assert.equal(dec.via, 'hook');
  assert.equal(dec.t, 20);
  const worker = read(path.join(s.sessionDir, 'worker-bbbb2222.jsonl'));
  assert.equal(worker[0].seq, 1);
  assert.equal(worker[0].plain_seq, undefined);
  const st = w.stats();
  assert.equal(st.counts.get('http.request'), 3);
});

test('redact mode: headers, cookies, ws key and message text are replaced; protocol constants stay', () => {
  const base = tmp();
  const s = openSession({ session: 'red', mode: 'redact', baseDir: base, env: {} });
  const w = createWriter({ sessionDir: s.sessionDir, mode: 'redact', salt: s.salt, delayMs: 0 });
  w.add(PAGE, 'http.request', {
    via: 'cdp', id: '1', method: 'POST', url: 'https://chat.zalo.me/api/x?zpw_ver=669&zpw_type=30&params=SECRETPARAMS',
    path: '/api/x', query: [['zpw_ver', '669'], ['zpw_type', '30'], ['params', 'SECRETPARAMS']],
    headers: { Cookie: 'zpw_sek=SEKVALUE', 'Content-Type': 'application/x-www-form-urlencoded' },
    cookies_sent: [{ cookie_name: 'zpw_sek', domain: '.zalo.me', cookie: 'SEKVALUE' }]
  });
  w.add(PAGE, 'http.response', { via: 'cdp', id: '1', status: 200, headers: { 'set-cookie': 'zpw_enk=ENKVALUE' }, cookies_set: [{ cookie_name: 'zpw_enk', cookie: 'ENKVALUE', http_only: true }], body_text: '{"error_code":0,"data":{"uid":"1234567890123456789","zpw_enk":"ENKVALUE"}}' });
  w.add(PAGE, 'ws.recv', {
    via: 'cdp', sock: 's1', dir: 'in', frame: 1, opcode: 2, len: 20, raw: { $b64: Buffer.from([1, 1, 0, 1, 9, 9, 9]).toString('base64'), len: 7 },
    header: { version: 1, cmd: 1, subCmd: 1 }, payload_text: '{"key":"WSKEYWSKEYWSKEY","encrypt":0}',
    decoded: { ok: true, stage: 'decoded', encrypt: 2, codec: 'deflate', decoded_text: '{"data":{"msgs":[{"content":"private words","uidFrom":"99"}]}}' }
  });
  w.add(PAGE, 'cookies.snapshot', { via: 'cdp', cookies: [{ cookie_name: 'zpw_sek', domain: '.chat.zalo.me', cookie: 'SEKVALUE' }] });
  w.close();
  const text = fs.readFileSync(path.join(s.sessionDir, 'page-aaaa1111.jsonl'), 'utf8');
  for (const secret of ['SEKVALUE', 'ENKVALUE', 'SECRETPARAMS', 'WSKEYWSKEY', 'private words', '1234567890123456789']) {
    assert.ok(!text.includes(secret), `${secret} leaked`);
  }
  const [req, res, recv, snap] = text.trim().split('\n').map((l) => JSON.parse(l));
  assert.deepEqual(req.query.slice(0, 2), [['zpw_ver', '669'], ['zpw_type', '30']]);
  assert.equal(req.headers['Content-Type'], 'application/x-www-form-urlencoded');
  assert.equal(req.cookies_sent[0].cookie_name, 'zpw_sek');
  assert.equal(res.cookies_set[0].cookie_name, 'zpw_enk');
  assert.equal(recv.raw.head, '01010001');
  assert.equal(recv.header.cmd, 1);
  assert.equal(recv.decoded.ok, true);
  assert.match(snap.cookies[0].cookie, /^<redacted:secret:/);
});

test('hook events: envelope fields are the launcher\'s, hook seq kept as hseq', () => {
  const base = tmp();
  const s = openSession({ session: 'hooks', mode: 'raw', baseDir: base, env: {} });
  const seen = [];
  const w = createWriter({ sessionDir: s.sessionDir, mode: 'raw', delayMs: 0, onRecord: (out) => seen.push(out) });
  w.addHookEvent(PAGE, { v: 1, t: 5, seq: 77, ctx: 'evil', source: 'page', kind: 'hook.installed', fn: 'api-class' });
  w.addHookEvent(PAGE, null);
  w.close();
  assert.equal(seen.length, 1);
  assert.deepEqual([seen[0].seq, seen[0].hseq, seen[0].ctx, seen[0].source, seen[0].via], [1, 77, 'page:chat.zalo.me', 'web', 'hook']);
  assert.deepEqual([...w.stats().hooks.get('api-class')], ['page:chat.zalo.me']);
});

test('web rules (data: URIs, viewer_key, long QR codes) are applied by lib/redact.js through the writer', () => {
  const base = tmp();
  const s = openSession({ session: 'pre', mode: 'redact', baseDir: base, env: {} });
  const w = createWriter({ sessionDir: s.sessionDir, mode: 'redact', salt: s.salt, delayMs: 0 });
  const png = 'iVBORw0KGgoAAAANSUhEUgAAAY8AAAGPCAYAAACkmlznAABC8ElEQVR4Xu29sa61VXZmXTkgboAUkTprQm4C7qGAxJ0RQOignblvBoGQ';
  const body = JSON.stringify({ error_code: 0, data: { code: '77972.1.1796495306600.7fd9fb35c059eaff8051c87cf3c6feaa', image: 'data:image/png;base64,' + png, zcloud: { viewer_key: '8c002641ce42851ddc52.-1.fb4017aa' }, short: { code: 7 } } });
  w.add(PAGE, 'http.response', { via: 'cdp', id: '1', status: 200, body_text: body });
  w.close();
  const text = fs.readFileSync(path.join(s.sessionDir, 'page-aaaa1111.jsonl'), 'utf8');
  for (const leak of [png.slice(0, 30), '7fd9fb35c059eaff', '8c002641ce42851ddc52']) assert.ok(!text.includes(leak), leak);
  const inner = JSON.parse(JSON.parse(text).body_text);
  assert.match(inner.data.image, /^data:image\/png;base64,<redacted:blob:len=\d+:[0-9a-f]{12}>$/);
  assert.equal(inner.data.short.code, 7);
});

test('binary bodies: raw mode writes a 0600 .bin file referenced from the record', () => {
  const base = tmp();
  const s = openSession({ session: 'bin-raw', mode: 'raw', baseDir: base, env: {} });
  const w = createWriter({ sessionDir: s.sessionDir, mode: 'raw', delayMs: 0 });
  const body = Buffer.from([0, 1, 2, 3, 250, 251]);
  w.add(PAGE, 'http.response', { via: 'cdp', id: '7', status: 200, duration_ms: 9, len: body.length, body_bin: { $b64: body.toString('base64'), len: body.length } });
  w.close();
  const [ev] = read(path.join(s.sessionDir, 'page-aaaa1111.jsonl'));
  assert.equal(ev.body_bin.$b64, undefined);
  assert.equal(ev.body_bin.len, 6);
  assert.equal(ev.body_bin.sha256, require('crypto').createHash('sha256').update(body).digest('hex'));
  const file = path.join(s.sessionDir, ev.body_bin.file);
  assert.ok(ev.body_bin.file.startsWith('bodies/') && ev.body_bin.file.endsWith('.bin'));
  assert.deepEqual(fs.readFileSync(file), body);
  assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  assert.equal(fs.statSync(path.dirname(file)).mode & 0o777, 0o700);
});

test('binary bodies: redact mode keeps size, hash and timing only, and writes no file', () => {
  const base = tmp();
  const s = openSession({ session: 'bin-red', mode: 'redact', baseDir: base, env: {} });
  const w = createWriter({ sessionDir: s.sessionDir, mode: 'redact', salt: s.salt, delayMs: 0 });
  const body = Buffer.from('not a real batch file');
  w.add(PAGE, 'http.response', { via: 'cdp', id: '8', status: 200, duration_ms: 9, len: body.length, body_bin: { $b64: body.toString('base64'), len: body.length } });
  w.close();
  const [ev] = read(path.join(s.sessionDir, 'page-aaaa1111.jsonl'));
  assert.deepEqual(Object.keys(ev.body_bin).sort(), ['$redacted', 'hmac', 'len']);
  assert.equal(ev.duration_ms, 9);
  assert.ok(!fs.existsSync(path.join(s.sessionDir, 'bodies')));
});

test('session.decode_aes.response_id links to the response, also for a URL-encoded cipher', () => {
  const base = tmp();
  const s = openSession({ session: 'rid', mode: 'redact', baseDir: base, env: {} });
  const w = createWriter({ sessionDir: s.sessionDir, mode: 'redact', salt: s.salt, delayMs: 0 });
  w.add(PAGE, 'http.response', { via: 'cdp', id: 'R1', status: 200, mime: 'text/javascript', body_text: '{"error_code":0,"data":"AB%2BCD%3D"}' });
  w.addHookEvent(PAGE, { kind: 'session.decode_aes', cipher: 'AB+CD=', plain: '{"data":1}' });
  w.add(PAGE, 'http.response', { via: 'cdp', id: 'R2', status: 200, body_text: '{"error_code":0,"data":"EFGH"}' });
  w.addHookEvent(PAGE, { kind: 'session.decode_aes', cipher: 'EFGH', plain: '{"data":2}' });
  w.close();
  const evs = read(path.join(s.sessionDir, 'page-aaaa1111.jsonl'));
  assert.deepEqual(evs.filter((e) => e.kind === 'session.decode_aes').map((e) => e.response_id), ['R1', 'R2']);
  assert.equal(evs[0].mime, 'text/javascript');
});
