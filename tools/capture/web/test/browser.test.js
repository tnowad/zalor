'use strict';

// End to end: the launcher drives a headless Chromium against a local page
// (served from a temp dir, see helpers/server.js) that uses XHR, fetch, a
// websocket speaking the Zalo frame format, crypto.subtle in the page and in a
// dedicated worker, and webpack-shaped modules. Skipped when no browser is found.

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync } = require('child_process');
const { start, findBrowser } = require('../launcher');
const { startServer, WS_KEY, COOKIE_SECRET } = require('./helpers/server');

let browser = null;
try { browser = findBrowser(); } catch (_) { /* skip */ }

function readSession(dir) {
  const files = {};
  for (const f of fs.readdirSync(dir).filter((n) => n.endsWith('.jsonl'))) {
    files[f] = fs.readFileSync(path.join(dir, f), 'utf8').trim().split('\n').map((l) => JSON.parse(l));
  }
  return files;
}

async function capture(raw) {
  const srv = await startServer();
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-web-e2e-'));
  // The browser's own stderr, shown when the capture finds no page (it usually says why).
  const browserLog = path.join(tmp, 'browser.log');
  const prevLog = process.env.ZALOR_WEB_BROWSER_LOG;
  process.env.ZALOR_WEB_BROWSER_LOG = browserLog;
  const seen = { recv: 0, workerResult: false, workerDecrypt: false, decrypts: 0 };
  let cap;
  const ready = new Promise((resolve) => {
    const check = () => { if (seen.recv >= 5 && seen.workerResult && seen.workerDecrypt && seen.decrypts >= 3) resolve(); };
    cap = start({
      session: raw ? 'e2e-raw' : 'e2e-redact', raw, url: srv.url, headless: true, browser,
      profile: path.join(tmp, 'profile'), out: path.join(tmp, 'out'), delayMs: 200, quiet: true, hookStatusMs: 1500,
      onRecord: (out) => {
        if (out.kind === 'ws.recv') seen.recv++;
        if (out.kind === 'worker.result') seen.workerResult = true;
        if (out.kind === 'webcrypto.decrypt') { seen.decrypts++; if (out.target.type === 'worker') seen.workerDecrypt = true; }
        check();
      }
    });
  });
  const c = await cap;
  if (prevLog === undefined) delete process.env.ZALOR_WEB_BROWSER_LOG; else process.env.ZALOR_WEB_BROWSER_LOG = prevLog;
  await Promise.race([ready, new Promise((r) => setTimeout(r, 20000).unref())]);
  await new Promise((r) => setTimeout(r, 2000)); // let hook.status arrive
  const result = await c.stop('test done');
  await srv.close();
  const files = readSession(result.sessionDir);
  if (!Object.keys(files).some((f) => f.startsWith('page-'))) {
    let log = '';
    try { log = fs.readFileSync(browserLog, 'utf8').slice(-4000); } catch (_) { /* none */ }
    const events = Object.values(files).flat().map((e) => `${e.kind}${e.reason ? ': ' + e.reason : ''}`);
    process.stderr.write(`no page captured with ${browser}\nevents: ${events.join('; ')}\nbrowser log:\n${log}\n`);
  }
  return { result, files, tmp, srv };
}

test('headless capture of the local test page (raw)', { skip: !browser && 'no Chromium found' }, async () => {
  const { result, files, tmp } = await capture(true);
  try {
    const all = Object.values(files).flat();
    const pageFile = Object.keys(files).find((f) => f.startsWith('page-'));
    const workerFile = Object.keys(files).find((f) => f.startsWith('worker-'));
    assert.ok(pageFile && workerFile, `page and worker files: ${Object.keys(files)}`);
    const page = files[pageFile];
    const worker = files[workerFile];
    assert.ok(all.every((e) => e.source === 'web' && e.target && e.target.type && typeof e.seq === 'number'));

    const fns = (evs) => evs.filter((e) => e.kind === 'hook.installed').map((e) => e.fn);
    for (const fn of ['base', 'webpack-global', 'webpack-require', 'session-cipher', 'api-class']) assert.ok(fns(page).includes(fn), `page ${fn}: ${fns(page)}`);
    assert.ok(fns(worker).includes('base'), `worker hooks: ${fns(worker)}`);
    const pageStatus = page.find((e) => e.kind === 'hook.status');
    assert.deepEqual(pageStatus && pageStatus.shapes.sort(), ['api-class', 'session-cipher']);

    // CDP HTTP linked to the hook plaintext.
    const bySeq = Object.fromEntries(page.map((e) => [e.seq, e]));
    const sms = page.find((e) => e.kind === 'http.request' && e.path === '/api/message/sms');
    assert.equal(sms.via, 'cdp');
    assert.equal(bySeq[sms.plain_seq].kind, 'session.encode_aes');
    assert.match(bySeq[sms.plain_seq].plain, /hello from test/);
    const smsResp = page.find((e) => e.kind === 'http.response' && e.id === sms.id);
    assert.equal(smsResp.status, 200);
    const dec = page.find((e) => e.kind === 'session.decode_aes');
    assert.equal(dec.response_id, sms.id);
    const gli = page.find((e) => e.kind === 'http.request' && e.path === '/api/login/getLoginInfo');
    assert.equal(bySeq[gli.encrypt_param_seq].api_name, 'getlogininfo');
    const gliResp = page.find((e) => e.kind === 'http.response' && e.id === gli.id);
    assert.ok(gliResp.cookies_set.some((c) => c.cookie_name === 'zpw_sek' && c.cookie === COOKIE_SECRET));
    assert.ok(page.some((e) => e.kind === 'login.step' && e.step === 'getLoginInfo'));
    assert.ok(page.some((e) => e.kind === 'api.request' && e.cmd_id === 1001));
    assert.ok(page.some((e) => e.kind === 'worker.call' && e.method === 'ping'));
    assert.ok(page.some((e) => e.kind === 'worker.result' && e.result === 'yes'));

    // Websocket from CDP, decoded by the launcher, and the client's own decrypt.
    const recv = page.filter((e) => e.kind === 'ws.recv');
    assert.equal(recv.length, 5);
    assert.ok(recv.every((e) => e.decoded && e.decoded.ok), JSON.stringify(recv.map((e) => e.decoded)));
    assert.equal(JSON.parse(recv[0].payload_text).key, WS_KEY);
    const m501 = recv.find((e) => e.header.cmd === 501);
    assert.equal(m501.decoded.stage, 'decoded');
    assert.equal(JSON.parse(m501.decoded.decoded_text).msgs[0].content, 'secret message text');
    assert.equal(recv.find((e) => e.header.cmd === 601).decoded.codec, 'gzip');
    assert.ok(page.some((e) => e.kind === 'ws.send' && e.header.cmd === 2));
    const sub = page.filter((e) => e.kind === 'webcrypto.decrypt');
    const cross = sub.find((e) => e.inflated && e.iv_hex === m501.decoded.iv_hex);
    assert.ok(cross, 'page decrypt of frame 501 matched by iv');
    assert.equal(cross.inflated.decoded_text, m501.decoded.decoded_text);
    assert.ok(page.some((e) => e.kind === 'webcrypto.import_key' && e.key_data.len === 32));

    // Worker: network and SubtleCrypto in the worker's own file.
    assert.ok(worker.some((e) => e.kind === 'http.request' && e.path === '/api/worker/echo'));
    assert.ok(worker.some((e) => e.kind === 'webcrypto.decrypt' && e.decoded_text === '{"worker":"secret plaintext"}'));

    assert.ok(result.stats.counts.get('ws.recv') >= 5);
    assert.ok(!all.some((e) => e.kind === 'capture.error'), JSON.stringify(all.filter((e) => e.kind === 'capture.error')));
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('headless capture in redact mode leaks none of the secrets and passes to_fixtures scan', { skip: !browser && 'no Chromium found' }, async () => {
  const { result, files, tmp } = await capture(false);
  try {
    const text = Object.keys(files).map((f) => fs.readFileSync(path.join(result.sessionDir, f), 'utf8')).join('');
    for (const secret of [COOKIE_SECRET, WS_KEY, 'secret message text', 'hello from test', '1234567890123456789', 'IMEI-TEST', 'dGVzdC1zZXNzaW9uLWtleS0']) {
      assert.ok(!text.includes(secret), `${secret} leaked`);
    }
    const all = Object.values(files).flat();
    const recv = all.filter((e) => e.kind === 'ws.recv');
    assert.equal(recv.length, 5);
    assert.ok(recv.every((e) => e.decoded.ok && e.raw.$redacted === 'bytes' && e.raw.head.length === 8));
    const toFixtures = path.join(__dirname, '..', '..', 'to_fixtures');
    let py = null;
    try { execFileSync('python3', ['--version']); py = 'python3'; } catch (_) { /* no python */ }
    if (py) {
      try {
        execFileSync(py, [toFixtures, 'scan', result.sessionDir], { stdio: 'pipe', encoding: 'utf8' });
      } catch (e) {
        assert.fail(`to_fixtures scan findings:\n${e.stdout}${e.stderr}`);
      }
      const dry = execFileSync(py, [toFixtures, 'convert', result.sessionDir, '--dry-run'], { encoding: 'utf8' });
      assert.match(dry, /ws_headers\.jsonl: 6/);
      assert.match(dry, /http_exchanges\.jsonl: \d+/);
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
