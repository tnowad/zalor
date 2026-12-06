'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { createRedactor, quoteBigInts, parseJsonLossless, splitQuery } = require('../lib/redact');

const SALT = Buffer.alloc(32, 7);
const PH = /^<redacted:[a-z]+(?::len=\d+)?:[0-9a-f]{12}>$/;

function r(opts) { return createRedactor(Object.assign({ salt: SALT, mode: 'redact' }, opts)); }

// Every string of the output, flattened.
function strings(v, out = []) {
  if (typeof v === 'string') out.push(v);
  else if (Array.isArray(v)) v.forEach((x) => strings(x, out));
  else if (v && typeof v === 'object') Object.values(v).forEach((x) => strings(x, out));
  return out;
}

test('secrets, phone numbers and message text become placeholders, structure stays', () => {
  const ev = {
    v: 1, kind: 'api.decrypt_resp', seq: 3,
    plain: {
      error_code: 0,
      data: {
        zpw_enk: 'q83vEjRWeJASNFZ4kBI0Vg==', zpw_sek: 'sek-cookie-value-123', zpw_kt: 'refresh-token-xyz',
        uid: '7712345678901234567', phone_number: '84901234567', dkey: 'dkey-secret',
        profile: { phonenum: '0901234567', display_name: 'Nguyen Van A', avatar: 'https://s120-ava-talk.zadn.vn/a/b/c/d.jpg' },
        msgs: [{ msgId: '123', content: 'hello there', ts: 1733400000000 }],
        settings: { keepalive: { keepalive_duration: 120 } }
      }
    }
  };
  const out = r().redactEvent(ev);
  const d = out.plain.data;
  for (const k of ['zpw_enk', 'zpw_sek', 'zpw_kt', 'uid', 'phone_number', 'dkey']) assert.match(d[k], PH, k);
  assert.match(d.profile.phonenum, /^<redacted:phone:/);
  assert.match(d.profile.display_name, /^<redacted:name:/);
  assert.match(d.msgs[0].content, /^<redacted:text:len=11:/);
  assert.equal(d.msgs[0].msgId, '123');
  assert.equal(d.msgs[0].ts, 1733400000000);
  assert.equal(d.settings.keepalive.keepalive_duration, 120);
  assert.equal(out.plain.error_code, 0);
  assert.equal(out.kind, 'api.decrypt_resp');
  assert.ok(d.profile.avatar.startsWith('https://s120-ava-talk.zadn.vn/'));
  const all = strings(out).join('\n');
  for (const secret of ['q83vEjRWeJASNFZ4kBI0Vg==', 'sek-cookie-value-123', 'refresh-token-xyz', '84901234567', '0901234567', 'Nguyen Van A', 'hello there', '7712345678901234567']) {
    assert.ok(!all.includes(secret), 'leaked ' + secret);
  }
});

test('placeholders are stable within a capture and differ across salts', () => {
  const a = r();
  const x = a.redactEvent({ kind: 'k', plain: { uid: '42424242' } }).plain.uid;
  const y = a.redactEvent({ kind: 'k', plain: { toid: '42424242' } }).plain.toid;
  assert.equal(x, y);
  const other = createRedactor({ salt: Buffer.alloc(32, 9), mode: 'redact' });
  assert.notEqual(other.redactEvent({ kind: 'k', plain: { uid: '42424242' } }).plain.uid, x);
});

test('learned values are scrubbed inside unrelated strings', () => {
  const red = r();
  red.redactEvent({ kind: 'k', plain: { uid: '9988776655' } });
  const out = red.redactEvent({ kind: 'k', error: 'user 9988776655 not found' });
  assert.ok(!out.error.includes('9988776655'));
  assert.match(out.error, /user <redacted:id:[0-9a-f]{12}> not found/);
});

test('scrub list from the user is applied everywhere', () => {
  const out = r({ scrub: ['My Real Name'] }).redactEvent({ kind: 'k', error: 'hi My Real Name!' });
  assert.equal(out.error.includes('My Real Name'), false);
});

test('URLs keep host, path and protocol params; other query values are redacted', () => {
  const url = 'https://wpa.chat.zalo.me/api/login/getLoginInfo?zpw_ver=698&zpw_type=25&imei=abc-def&params=AAAA%2BBBB%2FCCCC%3D&signkey=0123&computer_name=myhost';
  const out = r().redactEvent({ kind: 'http.request', url, query: splitQuery(url.split('?')[1]) });
  assert.ok(out.url.startsWith('https://wpa.chat.zalo.me/api/login/getLoginInfo?zpw_ver=698&zpw_type=25&imei=<redacted:secret:'));
  assert.ok(!out.url.includes('myhost'));
  const q = Object.fromEntries(out.query);
  assert.equal(q.zpw_ver, '698');
  assert.match(q.params, /^<redacted:blob:len=14:/);
  assert.match(q.imei, /^<redacted:secret:/);
  assert.match(q.computer_name, /^<redacted:id:/);
});

test('long numeric path segments in URLs are redacted', () => {
  const out = r().redactUrl('https://s120-ava-talk.zadn.vn/1/2/abcdef0123456789abcdef/x.jpg');
  assert.ok(!out.includes('abcdef0123456789abcdef'));
});

test('equal ciphertexts get equal placeholders in query, form and cipher fields', () => {
  const red = r();
  const ct = 'U2FsdGVkX1+abcdefghijklmnopqrstuv/w==';
  const a = red.redactEvent({ kind: 'http.request', query: [['params', ct]] }).query[0][1];
  const b = red.redactEvent({ kind: 'session.encode_aes', cipher: ct, plain: '{"a":1}' }).cipher;
  const c = red.redactEvent({ kind: 'http.request', body: { form: [['params', ct]] } }).body.form[0][1];
  const d = red.redactEvent({ kind: 'api.encrypt_param', sent: { params: ct } }).sent.params;
  assert.equal(a, b);
  assert.equal(a, c);
  assert.equal(a, d);
});

test('JSON inside opaque strings is parsed, redacted and re-serialized', () => {
  const plain = '{"toid":"7712345678901234567","message":"secret text","clientId":1733400000123,"imei":"x-y"}';
  const out = r().redactEvent({ kind: 'session.encode_aes', plain });
  const back = JSON.parse(out.plain);
  assert.deepEqual(Object.keys(back), ['toid', 'message', 'clientId', 'imei']);
  assert.match(back.toid, /^<redacted:id:/);
  assert.match(back.message, /^<redacted:text:len=11:/);
  assert.equal(back.clientId, 1733400000123);
  assert.ok(!out.plain.includes('secret text'));
});

test('non-JSON opaque payloads are replaced whole', () => {
  const out = r().redactEvent({ kind: 'ws.recv', payload_text: 'hello raw text' });
  assert.match(out.payload_text, /^<redacted:opaque:len=14:/);
});

test('websocket AUTHEN key inside payload_text is redacted', () => {
  const out = r().redactEvent({ kind: 'ws.recv', header: { version: 1, cmd: 1, subCmd: 1 }, payload_text: '{"error_code":0,"key":"c2VjcmV0LWtleS1ieXRlcy0xMjM0NTY3OA==","encrypt":0,"data":{}}' });
  const p = JSON.parse(out.payload_text);
  assert.match(p.key, /^<redacted:secret:/);
  assert.equal(p.encrypt, 0);
  assert.deepEqual(out.header, { version: 1, cmd: 1, subCmd: 1 });
});

test('bytes are replaced by length, a short head and an HMAC; ws raw keeps 4 header bytes', () => {
  const raw = { $b64: Buffer.from([1, 0xf5, 0x01, 1, 0x7b, 0x22, 0x61]).toString('base64'), len: 7 };
  const red = r();
  const out = red.redactEvent({ kind: 'ws.recv', raw, di: { args: [{ $b64: Buffer.from('0123456789abcdef').toString('base64'), len: 16 }] } });
  assert.deepEqual(Object.keys(out.raw).sort(), ['$redacted', 'head', 'hmac', 'len']);
  assert.equal(out.raw.head, '01f50101');
  assert.equal(out.raw.len, 7);
  assert.equal(out.di.args[0].head, '3031');
  assert.equal(JSON.stringify(out).includes(raw.$b64), false);
});

test('64-bit integers survive JSON-in-string processing', () => {
  assert.equal(quoteBigInts('{"a":7712345678901234567,"b":"7","c":[1,-1234567890123456789],"d":"x\\"1234567890123456789"}'),
    '{"a":"7712345678901234567","b":"7","c":[1,"-1234567890123456789"],"d":"x\\"1234567890123456789"}');
  assert.deepEqual(parseJsonLossless('{"msgId":7712345678901234567}'), { msgId: '7712345678901234567' });
  assert.equal(parseJsonLossless('not json'), undefined);
});

test('headers keep content-type only', () => {
  const out = r().redactEvent({ kind: 'http.request', headers: { 'Content-Type': 'application/x-www-form-urlencoded', Authorization: 'Bearer abc' } });
  assert.equal(out.headers['Content-Type'], 'application/x-www-form-urlencoded');
  assert.match(out.headers.Authorization, /^<redacted:header:/);
});

test('raw mode passes events through unchanged', () => {
  const ev = { kind: 'x', plain: { zpw_enk: 'k' } };
  assert.equal(createRedactor({ mode: 'raw' }).redactEvent(ev), ev);
});

test('redact mode refuses a missing or short salt', () => {
  assert.throws(() => createRedactor({ mode: 'redact' }));
  assert.throws(() => createRedactor({ mode: 'redact', salt: Buffer.alloc(4) }));
  assert.throws(() => createRedactor({ mode: 'other', salt: SALT }));
});

test('unknown long base64 and hex blobs are redacted, short protocol strings kept', () => {
  const out = r().redactEvent({ kind: 'k', plain: { foo: 'A'.repeat(40), zcid_like: 'ABCDEF0123456789ABCDEF0123456789AB', enc_ver: 'v2', lang: 'vi' } });
  assert.match(out.plain.foo, /^<redacted:blob:/);
  assert.match(out.plain.zcid_like, /^<redacted:blob:/);
  assert.equal(out.plain.enc_ver, 'v2');
  assert.equal(out.plain.lang, 'vi');
});

// ------------------------------------------- rules added after the first real capture

const { categoryForKey, isIp, KEY_RULES, QUERY_ALLOW } = require('../lib/redact');

test('viewer_key and any *_key / *key / *_token name are secrets (L1)', () => {
  const out = r().redactEvent({
    kind: 'api.decrypt_resp',
    plain: { data: {
      zcloud: { enk: 'e', viewer_key: 'vk1.abc-DEF_ghi' }, zfamily: { viewer_key: 'vk2.xyz' },
      auth_ext_info: { viewer_key: 'vk3.zzz' }, viewerkey: 'vk4', someApiKey: 'k5-plain', csrf_token: 'tok-6', refreshToken2: 'n'
    } }
  });
  const d = out.plain.data;
  for (const v of [d.zcloud.viewer_key, d.zfamily.viewer_key, d.auth_ext_info.viewer_key, d.viewerkey, d.someApiKey, d.csrf_token]) {
    assert.match(v, /^<redacted:secret:/);
  }
  assert.equal(d.refreshToken2, 'n', 'only names that end in key/token');
  assert.equal(categoryForKey('Viewer_Key'), 'secret');
  assert.equal(categoryForKey('public_key'), 'id', 'exact rules win over patterns');
  // Same rule inside query strings and JSON-in-string payloads.
  const q = r().redactEvent({ kind: 'http.request', url: 'https://h/p?viewer_key=abc123&zpw_ver=698', body_text: '{"viewer_key":"abc123"}' });
  assert.ok(!q.url.includes('abc123'));
  assert.ok(!JSON.stringify(q).includes('abc123'));
});

test('public_ip and any IPv4 / IPv6 value are redacted (L2)', () => {
  const red = r();
  const out = red.redactEvent({
    kind: 'api.decrypt_resp',
    plain: { data: { public_ip: '203.0.113.7', client_ip: '2001:db8::5', other: '198.51.100.23', v6: 'fe80::1ff:fe23:4567:890a', detail: 'seen from 192.0.2.44 today' } }
  });
  const d = out.plain.data;
  assert.match(d.public_ip, /^<redacted:ip:/);
  assert.match(d.client_ip, /^<redacted:ip:/);
  assert.match(d.other, /^<redacted:ip:/);
  assert.match(d.v6, /^<redacted:ip:/);
  assert.match(d.detail, /^seen from <redacted:ip:[0-9a-f]{12}> today$/);
  // Learned: scrubbed from later strings too.
  assert.ok(!red.redactEvent({ kind: 'k', error: 'peer 203.0.113.7 reset' }).error.includes('203.0.113.7'));
  // Not IPs: versions with a part > 255, times, three-part versions, UA tokens.
  assert.equal(isIp('108.0.5359.215'), false);
  assert.equal(isIp('12:30:45'), false);
  const keep = r().redactEvent({ kind: 'k', plain: { a: '26.11.20', b: '12:30:45', c: 'Chrome/130.0.0.0 Safari' } }).plain;
  assert.deepEqual(keep, { a: '26.11.20', b: '12:30:45', c: 'Chrome/130.0.0.0 Safari' });
});

test('avatar URLs keep only scheme and host (L3)', () => {
  const avatar = 'https://s120-ava-talk.zadn.vn/a/b/c/d/0f1e2d3c4b5a69788796a5b4c3d2e1f0.jpg';
  const out = r().redactEvent({
    kind: 'http.response',
    body_text: JSON.stringify({ data: { avatar, display_name: 'X', profile: { avatar, avatar_120: avatar, bgavatar: avatar } } })
  });
  const d = JSON.parse(out.body_text).data;
  for (const v of [d.avatar, d.profile.avatar, d.profile.avatar_120, d.profile.bgavatar]) {
    assert.match(v, /^https:\/\/s120-ava-talk\.zadn\.vn\/<redacted:media:[0-9a-f]{12}>$/);
  }
  assert.equal(d.avatar, d.profile.avatar, 'equal URLs, equal placeholders');
  assert.ok(!out.body_text.includes('0f1e2d3c4b5a69788796a5b4c3d2e1f0'));
  // A hex file name with an extension is hashed in any URL, not just avatars.
  assert.ok(!r().redactUrl('https://cdn.example/x/0f1e2d3c4b5a69788796a5b4c3d2e1f0.png').includes('0f1e2d3c'));
});

test('image CDN URLs on profile objects are media, whatever the key', () => {
  const out = r().redactEvent({ kind: 'k', plain: { profile: { cover: 'https://cover.zadn.vn/u/1/abc.jpg', thumbnail_img: 'https://s1.zdn.vn/p.png', status: 'ok' } } });
  assert.match(out.plain.profile.cover, /^https:\/\/cover\.zadn\.vn\/<redacted:media:/);
  assert.match(out.plain.profile.thumbnail_img, /^https:\/\/s1\.zdn\.vn\/<redacted:media:/);
  // Profile status is free text now (web-1 audit), even when it is short.
  assert.match(out.plain.profile.status, /^<redacted:text:len=2:/);
});

test('zcid_ext is a secret in params, query pairs and URLs (L4)', () => {
  const red = r();
  const out = red.redactEvent({
    kind: 'http.request',
    url: 'https://wpa.chat.zalo.me/api/login/getLoginInfo?zcid=Z&zcid_ext=ab12cd3&enc_ver=v2',
    query: [['zcid_ext', 'ab12cd3'], ['enc_ver', 'v2']],
    sent: { zcid_ext: 'ab12cd3' }
  });
  assert.ok(!JSON.stringify(out).includes('ab12cd3'));
  assert.match(out.query[0][1], /^<redacted:secret:/);
  assert.equal(out.query[1][1], 'v2');
  assert.match(out.sent.zcid_ext, /^<redacted:secret:/);
  assert.equal(QUERY_ALLOW.has('zcid_ext'), false);
  assert.equal(KEY_RULES.get('zcid_ext'), 'secret');
});

test('the home directory in file:// URLs and paths becomes ~ (L5)', () => {
  const red = r({ home: '/home/alice' });
  const start = red.redactEvent({ kind: 'capture.start', source: 'page', href: 'file:///home/alice/Projects/zalo-for-linux/app/pc-dist/login.html' });
  assert.equal(start.href, 'file://~/Projects/zalo-for-linux/app/pc-dist/login.html');
  const wasm = red.redactEvent({ kind: 'wasm.instantiate', module: 'libzproto_wasm', url: 'file:///home/alice/app/pc-dist/lazy/libzproto_wasm_bg.wasm' });
  assert.equal(wasm.url, 'file://~/app/pc-dist/lazy/libzproto_wasm_bg.wasm');
  const err = red.redactEvent({ kind: 'capture.error', where: 'x', error: 'at f (file:///home/alice/app/a.js:1:2)' });
  assert.equal(err.error, 'at f (file://~/app/a.js:1:2)');
  // Another user's home (copied capture) is caught by the generic pattern.
  assert.equal(red.redactEvent({ kind: 'k', href: 'file:///home/bob/x.html' }).href, 'file://~/x.html');
  assert.equal(red.redactEvent({ kind: 'k', href: 'file:///Users/carol/x.html' }).href, 'file://~/x.html');
  // Prefix only: /home/alice2 is a different directory, still caught generically.
  assert.equal(red.stripHome('/home/alicex/y'), '~/y');
  assert.equal(red.stripHome('/opt/app/x'), '/opt/app/x');
});

test('account timestamps under profile.* are redacted (L6)', () => {
  const out = r().redactEvent({
    kind: 'http.response',
    body_text: JSON.stringify({ data: { profile: { time: 1733400000, createdTs: 1733400000123, last_update: '1733400000', iden_hash: 'h', sub: { dob: 946684800 } }, time: 1733400000, server_time: 5 } })
  });
  const d = JSON.parse(out.body_text).data;
  assert.match(d.profile.time, /^<redacted:time:/);
  assert.match(d.profile.createdTs, /^<redacted:time:/);
  assert.match(d.profile.last_update, /^<redacted:time:/);
  assert.match(d.profile.sub.dob, /^<redacted:time:/);
  assert.equal(d.profile.iden_hash, 'h');
  assert.equal(d.time, 1733400000, 'timestamps outside a profile are kept');
  assert.equal(d.server_time, 5);
});

test('hook.installed method names are kept, not mistaken for base64', () => {
  const methods = ['mergeServerConfig', 'genUrlWaitingConfirmForLinking', 'isLinkingTrustDeviceEnabledForThisUser'];
  const out = r().redactEvent({ kind: 'hook.installed', fn: 'di:key_sync', methods });
  assert.deepEqual(out.methods, methods);
  // Outside hook.installed the greedy blob rule still applies.
  assert.match(r().redactEvent({ kind: 'k', methods: ['isLinkingTrustDeviceEnabledForThisUser'] }).methods[0], /^<redacted:blob:/);
});

test('new hook event fields survive redaction', () => {
  const red = r();
  const sk = red.redactEvent({ kind: 'session.set_key', has_key: true, key_type: 'string', key_len: 44, key_bytes: 32 });
  assert.deepEqual([sk.has_key, sk.key_len, sk.key_bytes], [true, 44, 32]);
  const dec = red.redactEvent({ kind: 'session.decode_aes', cipher: 'U2FsdGVkX1+abcdefghijklmnopqrstuv/w==', plain: null, key: null, ok: false, attempts: 4 });
  assert.deepEqual([dec.ok, dec.attempts], [false, 4]);
  const db = red.redactEvent({ kind: 'db.error', fn: 'waitForDBMigrate', call: 2, phase: 'reject', ms: 10, error: 'migrate failed' });
  assert.deepEqual([db.fn, db.call, db.phase, db.error], ['waitForDBMigrate', 2, 'reject', 'migrate failed']);
  const sm = red.redactEvent({ kind: 'config.service_map', has_new: true, new_keys: ['chat'], v3_keys: ['chat', 'downloadStickerUrl'] });
  assert.deepEqual(sm.v3_keys, ['chat', 'downloadStickerUrl']);
  const ws = red.redactEvent({ kind: 'ws.connect', sock: 's1', url: 'wss://ws1.chat.zalo.me/?zpw_ver=698&t=1733400000000' });
  assert.ok(ws.url.startsWith('wss://ws1.chat.zalo.me/?zpw_ver=698'));
});

// ------------------------------------------------ web-1 leak audit rules

const UID_A = '7712345678901234567';
const UID_B = '8812345678901234568';
const GRID = '6612345678901234569';
const GLOBAL_ID = 'AB12CD34EF56GH78IJ90KL12MN34OP56';

test('ids used as object keys get the placeholder of the equal value (profiles, changed_profiles)', () => {
  const red = r();
  const plain = JSON.stringify({ data: { profiles: { [UID_A]: { id: UID_A, zaloName: 'Ten A' } }, changed_profiles: { [UID_B]: { id: UID_B } } } });
  const out = red.redactEvent({ kind: 'session.decode_aes', plain });
  const d = JSON.parse(out.plain).data;
  const [ka] = Object.keys(d.profiles);
  const [kb] = Object.keys(d.changed_profiles);
  assert.match(ka, PH);
  assert.match(kb, PH);
  assert.equal(d.profiles[ka].id, ka, 'key and id value share a placeholder');
  assert.equal(d.changed_profiles[kb].id, kb);
  assert.equal(ka, red.redactEvent({ kind: 'k', plain: { uid: UID_A } }).plain.uid, 'same placeholder as a uid value');
  assert.ok(!out.plain.includes(UID_A) && !out.plain.includes(UID_B));
});

test('group-id and globalId maps: gridInfoMap, gridVerMap (JSON in string), gid/decrypt data.data', () => {
  const red = r();
  const out = red.redactEvent({
    kind: 'session.decode_aes',
    plain: JSON.stringify({ data: { gridInfoMap: { [GRID]: { name: 'Nhom', memVerList: [UID_A + '_3', UID_B + '_0'], adminIds: [UID_A], totalMember: 2 } }, gridVerMap: { [GRID]: '5' } } })
  });
  const d = JSON.parse(out.plain).data;
  const [g] = Object.keys(d.gridInfoMap);
  assert.match(g, PH);
  assert.equal(Object.keys(d.gridVerMap)[0], g);
  assert.equal(d.gridVerMap[g], '5');
  const info = d.gridInfoMap[g];
  assert.equal(info.totalMember, 2);
  assert.match(info.memVerList[0], /^<redacted:id:[0-9a-f]{12}>_3$/, 'uid_version keeps the version');
  assert.equal(info.memVerList[0].split('_')[0], info.adminIds[0], 'uid part links to the plain uid');
  const enc = red.redactEvent({ kind: 'session.encode_aes', plain: JSON.stringify({ gridVerMap: JSON.stringify({ [GRID]: 0 }) }) });
  assert.ok(!enc.plain.includes(GRID));
  const gid = red.redactEvent({ kind: 'session.decode_aes', plain: JSON.stringify({ data: { data: { [GLOBAL_ID]: UID_A } } }) });
  const gd = JSON.parse(gid.plain).data.data;
  assert.match(Object.keys(gd)[0], PH);
  assert.ok(!gid.plain.includes(GLOBAL_ID));
  // UID_A was learned above: the value is scrubbed even under a neutral key.
  assert.ok(!gid.plain.includes(UID_A));
});

test('short numeric and config keys are not ids', () => {
  const out = r().redactEvent({ kind: 'k', plain: { queueStatus: { '603_0': 1 }, retries: { 1000: 2 }, enable: { 1: true }, domains_map: { 'a-b123-c.zadn.vn': 'x' } } });
  assert.deepEqual(Object.keys(out.plain.queueStatus), ['603_0']);
  assert.deepEqual(Object.keys(out.plain.retries), ['1000']);
  assert.deepEqual(Object.keys(out.plain.enable), ['1']);
  assert.deepEqual(Object.keys(out.plain.domains_map), ['a-b123-c.zadn.vn']);
});

test('id lists and fields: friend_pversion_map, friend_ids, labelData conversations, chatEntries/data_list/items ids', () => {
  const red = r();
  const plain = JSON.stringify({
    friend_pversion_map: [UID_A + '_12'], friend_ids: JSON.stringify([UID_B]), globalMsgId: '123456789012', send2me_id: UID_A,
    data: {
      labelData: JSON.stringify([{ id: 1, text: 'Work', conversations: [UID_A, 'g' + GRID] }]),
      chatEntries: [{ id: UID_A, type: 0 }], data_list: [{ id: UID_B }], items: [{ id: UID_A, ts: 5 }]
    }
  });
  const out = red.redactEvent({ kind: 'session.encode_aes', plain });
  const p = JSON.parse(out.plain);
  assert.match(p.friend_pversion_map[0], /^<redacted:id:[0-9a-f]{12}>_12$/);
  assert.match(JSON.parse(p.friend_ids)[0], PH);
  assert.match(p.globalMsgId, PH);
  assert.match(p.send2me_id, PH);
  const label = JSON.parse(p.data.labelData)[0];
  assert.equal(label.id, 1);
  label.conversations.forEach((c) => assert.match(c, PH));
  assert.match(p.data.chatEntries[0].id, PH);
  assert.equal(p.data.chatEntries[0].type, 0);
  assert.match(p.data.data_list[0].id, PH);
  assert.match(p.data.items[0].id, PH);
  assert.equal(p.data.items[0].ts, 5);
  for (const v of [UID_A, UID_B, GRID, '123456789012']) assert.ok(!out.plain.includes(v), 'leaked ' + v);
});

test('ids of ordinary objects stay (msg ids, request ids)', () => {
  const out = r().redactEvent({ kind: 'k', id: 'L1', plain: { msgs: [{ id: '1234567' }], other: { id: 42 } } });
  assert.equal(out.id, 'L1');
  assert.equal(out.plain.msgs[0].id, '1234567');
  assert.equal(out.plain.other.id, 42);
});

test('chatUid inside an HTTP body_text is redacted', () => {
  const out = r().redactEvent({ kind: 'http.response', body_text: JSON.stringify({ error_code: 0, data: { chatUid: UID_A, status: 2 } }) });
  const d = JSON.parse(out.body_text).data;
  assert.match(d.chatUid, PH);
  assert.equal(d.status, 2);
  assert.ok(!out.body_text.includes(UID_A));
});

test('personal fields: profile status text, sdob, dob, deviceName', () => {
  const out = r().redactEvent({
    kind: 'session.decode_aes',
    plain: JSON.stringify({ data: [{ userId: UID_A, displayName: 'A', status: 'goi 0901234567', sdob: '01/02/1990', dob: 631152000 }], profile: { status: 'busy' } }),
    payload_text: JSON.stringify({ data: { deviceName: 'Chrome tren Linux' } })
  });
  const p = JSON.parse(out.plain);
  assert.match(p.data[0].status, /^<redacted:text:len=\d+:/);
  assert.match(p.data[0].sdob, PH);
  assert.match(String(p.data[0].dob), PH);
  assert.match(p.profile.status, /^<redacted:text:/);
  assert.match(JSON.parse(out.payload_text).data.deviceName, /^<redacted:name:/);
  for (const v of ['0901234567', '01/02/1990', '631152000', 'Chrome tren Linux']) assert.ok(!JSON.stringify(out).includes(v), 'leaked ' + v);
});

test('protocol status enums outside profiles are kept', () => {
  const out = r().redactEvent({ kind: 'ws.recv', payload_text: JSON.stringify({ data: { syncId: 'x', status: 3, state: { status: 'pending' } } }) });
  const d = JSON.parse(out.payload_text).data;
  assert.equal(d.status, 3);
  assert.equal(d.state.status, 'pending');
});

test('webcrypto iv_hex / aad_hex get the same placeholder as in ws.recv.decoded', () => {
  const red = r();
  const iv = '00112233445566778899aabbccddeeff';
  const aad = '0102030405060708090a0b0c0d0e0f10';
  const wc = red.redactEvent({ kind: 'webcrypto.decrypt', alg: 'AES-GCM', iv_hex: iv, aad_hex: aad, tag_length: 128 });
  const ws = red.redactEvent({ kind: 'ws.recv', decoded: { ok: true, iv_hex: iv, aad_hex: aad } });
  assert.match(wc.iv_hex, PH);
  assert.match(wc.aad_hex, PH);
  assert.equal(wc.iv_hex, ws.decoded.iv_hex);
  assert.equal(wc.aad_hex, ws.decoded.aad_hex);
  assert.equal(wc.tag_length, 128);
});

test('byte records of key material and wasm buffers have no head', () => {
  const red = r();
  const key = { $b64: Buffer.alloc(32, 0xab).toString('base64'), len: 32 };
  const ik = red.redactEvent({ kind: 'webcrypto.import_key', alg: 'AES-GCM', format: 'raw', key_data: key });
  assert.equal(ik.key_data.$redacted, 'bytes');
  assert.equal(ik.key_data.len, 32);
  assert.equal(ik.key_data.head, undefined);
  const wasm = red.redactEvent({ kind: 'wasm.call', in: [{ arg: 0, len: 32, bytes: key }], retptr: { words: [1, 2, 0, 0], bytes: key } });
  assert.equal(wasm.in[0].bytes.head, undefined);
  assert.equal(wasm.retptr.bytes.head, undefined);
  const di = red.redactEvent({ kind: 'di.call', args: [key] });
  assert.equal(di.args[0].head, undefined);
  // Elsewhere the 2-byte head stays (zlib header of decrypted output, etc.).
  const dec = red.redactEvent({ kind: 'webcrypto.decrypt', output: key });
  assert.equal(dec.output.head, 'abab');
  // Under a secret key, in any event, no head either.
  assert.equal(red.redactEvent({ kind: 'k', plain: { key_data: key } }).plain.key_data.head, undefined);
});

test('binary bodies (body_bin) keep size and hash only', () => {
  const out = r().redactEvent({ kind: 'http.response', duration_ms: 12, body_bin: { $b64: Buffer.from('batch-file').toString('base64'), len: 10 } });
  assert.deepEqual(Object.keys(out.body_bin).sort(), ['$redacted', 'hmac', 'len']);
  assert.equal(out.body_bin.len, 10);
  assert.equal(out.duration_ms, 12);
});

test('avatar URLs hash every path segment, in media fields and in request URLs alike', () => {
  const red = r();
  const url = 'https://s120-ava-talk.zadn.vn/a/b/c/0f1e2d3c4b5a69788796a5b4c3d2e1f0.jpg';
  const req = red.redactEvent({ kind: 'http.request', url, response_url: url });
  assert.match(req.url, /^https:\/\/s120-ava-talk\.zadn\.vn\/<redacted:media:[0-9a-f]{12}>$/);
  assert.equal(req.response_url, req.url);
  const field = red.redactEvent({ kind: 'k', plain: { avatar: url } });
  assert.equal(field.plain.avatar, req.url, 'same placeholder links the field to the request');
  assert.ok(!req.url.includes('/a/b/c'));
});

test('control act / act_type enums are kept below a text key', () => {
  const out = r().redactEvent({ kind: 'ws.recv', decoded: { decoded_text: JSON.stringify({ data: { controls: [{ content: { act: 'transfer_sync2', act_type: 'upload_batch', data: JSON.stringify({ msgUrl: 'x y' }) } }] } }) } });
  const c = JSON.parse(out.decoded.decoded_text).data.controls[0].content;
  assert.equal(c.act, 'transfer_sync2');
  assert.equal(c.act_type, 'upload_batch');
  assert.ok(!c.data.includes('x y'));
});

test('web rules now in redact.js: data: URIs, viewer_key, long QR code', () => {
  const png = Buffer.alloc(300, 1).toString('base64');
  const body = JSON.stringify({ error_code: 0, data: { code: '77972.1.1796495306600.7fd9fb35c059eaff8051c87cf3c6feaa', image: 'data:image/png;base64,' + png, zcloud: { viewer_key: '8c002641ce42851ddc52.-1.fb4017aa' }, short: { code: 7 }, err: { code: 'E_OK' } } });
  const out = r().redactEvent({ kind: 'http.response', body_text: body });
  const d = JSON.parse(out.body_text).data;
  assert.match(d.code, /^<redacted:secret:/);
  assert.match(d.image, /^data:image\/png;base64,<redacted:blob:len=\d+:[0-9a-f]{12}>$/);
  assert.match(d.zcloud.viewer_key, /^<redacted:secret:/);
  assert.equal(d.short.code, 7);
  assert.equal(d.err.code, 'E_OK');
  assert.ok(!out.body_text.includes(png.slice(0, 40)));
});

test('the mime field is not mistaken for a blob', () => {
  assert.equal(r().redactEvent({ kind: 'http.response', mime: 'application/octet-stream' }).mime, 'application/octet-stream');
});

test('long numeric values of an id-keyed map are ids (gid/decrypt globalId -> uid, "-1" entry)', () => {
  const red = r();
  const out = red.redactEvent({ kind: 'session.decode_aes', plain: JSON.stringify({ data: { data: { [GLOBAL_ID]: '9912345678901234567', '-1': '-9812345678901234567' } }, gridVerMap: { [GRID]: '1733400000000' } }) });
  const p = JSON.parse(out.plain);
  for (const v of Object.values(p.data.data)) assert.match(v, PH);
  assert.equal(Object.values(p.gridVerMap)[0], '1733400000000', 'versions/timestamps stay');
});
