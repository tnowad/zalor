'use strict';

// Local test server: serves test/site from a temp dir copy, a few Zalo-shaped
// API routes, and a websocket that speaks the Zalo frame format (AUTHEN key,
// then encrypt 1/2/3 frames). Listens on 127.0.0.1 only.

const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const zlib = require('zlib');
const crypto = require('crypto');
const { WebSocketServer } = require('ws');

const WS_KEY = Buffer.alloc(32, 0x42).toString('base64');
const COOKIE_SECRET = 'zpwSekSECRETcookieValue0123456789';

function frame(cmd, sub, obj) {
  const body = Buffer.from(JSON.stringify(obj), 'utf8');
  return Buffer.concat([Buffer.from([1, cmd & 0xff, cmd >> 8, sub]), body]);
}

function gcm(plain) {
  const iv = crypto.randomBytes(16);
  const aad = crypto.randomBytes(16);
  const c = crypto.createCipheriv('aes-256-gcm', Buffer.from(WS_KEY, 'base64'), iv);
  c.setAAD(aad);
  const ct = Buffer.concat([c.update(plain), c.final(), c.getAuthTag()]);
  return encodeURIComponent(Buffer.concat([iv, aad, ct]).toString('base64'));
}

function copySite() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-web-site-'));
  const src = path.join(__dirname, '..', 'site');
  for (const f of fs.readdirSync(src)) fs.copyFileSync(path.join(src, f), path.join(dir, f));
  return dir;
}

async function startServer() {
  const root = copySite();
  const seen = { requests: [] };
  const server = http.createServer((req, res) => {
    const u = new URL(req.url, 'http://x');
    seen.requests.push(`${req.method} ${u.pathname}`);
    let body = '';
    req.on('data', (c) => { body += c; });
    req.on('end', () => {
      const json = (obj, headers = {}) => {
        res.writeHead(200, Object.assign({ 'content-type': 'application/json; charset=utf-8' }, headers));
        res.end(JSON.stringify(obj));
      };
      if (u.pathname === '/api/message/sms') {
        const reply = Buffer.from('ENC:' + JSON.stringify({ msgId: '42' })).toString('base64');
        return json({ error_code: 0, data: reply });
      }
      if (u.pathname === '/api/login/getLoginInfo') {
        const reply = Buffer.from('P:' + JSON.stringify({ uid: '777' })).toString('base64');
        return json({ error_code: 0, data: reply }, { 'set-cookie': [`zpw_sek=${COOKIE_SECRET}; Path=/; HttpOnly`, 'zpw_ver=1; Path=/'] });
      }
      if (u.pathname === '/api/worker/echo') return json({ ok: 'yes' });
      const file = path.join(root, path.basename(u.pathname === '/' ? 'index.html' : u.pathname));
      fs.readFile(file, (err, data) => {
        if (err) { res.writeHead(404); res.end(); return; }
        const type = file.endsWith('.html') ? 'text/html' : 'text/javascript';
        res.writeHead(200, { 'content-type': type + '; charset=utf-8' });
        res.end(data);
      });
    });
  });
  const wss = new WebSocketServer({ server, path: '/ws' });
  wss.on('connection', (sock) => {
    sock.send(frame(1, 1, { error_code: 0, key: WS_KEY, encrypt: 0, data: { ctrl_qCmds: [] } }));
    sock.on('message', (data) => {
      const cmd = data[1] | (data[2] << 8);
      if (cmd !== 2) return;
      sock.send(frame(2, 1, { error_code: 0, encrypt: 0, data: { eventId: 1 } }));
      sock.send(frame(501, 0, { error_code: 0, encrypt: 2, data: gcm(zlib.deflateSync(JSON.stringify({ n: 1, msgs: [{ content: 'secret message text' }] }))) }));
      sock.send(frame(502, 0, { error_code: 0, encrypt: 3, data: gcm(Buffer.from(JSON.stringify({ n: 2 }))) }));
      sock.send(frame(601, 0, { error_code: 0, encrypt: 1, data: zlib.gzipSync(JSON.stringify({ n: 3 })).toString('base64') }));
    });
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const { port } = server.address();
  return {
    url: `http://127.0.0.1:${port}/`,
    seen,
    WS_KEY,
    COOKIE_SECRET,
    close: () => new Promise((r) => { wss.close(); server.closeAllConnections(); server.close(() => { fs.rmSync(root, { recursive: true, force: true }); r(); }); })
  };
}

module.exports = { startServer, frame, gcm, WS_KEY, COOKIE_SECRET };
