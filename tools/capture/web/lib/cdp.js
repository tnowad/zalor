'use strict';

// Minimal CDP client over Chromium's --remote-debugging-pipe (fd 3 = to the
// browser, fd 4 = from the browser, NUL-delimited JSON). The pipe, unlike
// --remote-debugging-port, is not reachable by other local processes.

const { EventEmitter } = require('events');

class CdpPipe extends EventEmitter {
  constructor(toBrowser, fromBrowser) {
    super();
    this.out = toBrowser;
    this.nextId = 0;
    this.pending = new Map();
    this.closed = false;
    let buf = '';
    fromBrowser.setEncoding('utf8');
    fromBrowser.on('data', (chunk) => {
      buf += chunk;
      let i;
      while ((i = buf.indexOf('\0')) >= 0) {
        const msg = buf.slice(0, i);
        buf = buf.slice(i + 1);
        if (msg) this._dispatch(msg);
      }
    });
    const onClose = () => this._close();
    fromBrowser.on('close', onClose);
    fromBrowser.on('end', onClose);
    fromBrowser.on('error', onClose);
    toBrowser.on('error', onClose);
  }

  _dispatch(text) {
    let msg;
    try { msg = JSON.parse(text); } catch (_) { return; }
    if (msg.id !== undefined) {
      const p = this.pending.get(msg.id);
      if (!p) return;
      this.pending.delete(msg.id);
      if (msg.error) p.reject(Object.assign(new Error(`${p.method}: ${msg.error.message}`), { code: msg.error.code }));
      else p.resolve(msg.result || {});
      return;
    }
    this.emit('event', msg.method, msg.params || {}, msg.sessionId || null);
  }

  _close() {
    if (this.closed) return;
    this.closed = true;
    for (const p of this.pending.values()) p.reject(new Error(`${p.method}: CDP pipe closed`));
    this.pending.clear();
    this.emit('close');
  }

  send(method, params = {}, sessionId = null) {
    if (this.closed) return Promise.reject(new Error(`${method}: CDP pipe closed`));
    const id = ++this.nextId;
    const msg = { id, method, params };
    if (sessionId) msg.sessionId = sessionId;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject, method });
      try { this.out.write(JSON.stringify(msg) + '\0'); } catch (e) { this.pending.delete(id); reject(e); }
    });
  }
}

module.exports = { CdpPipe };
