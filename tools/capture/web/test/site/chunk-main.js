(self.webpackChunkzalo_test = self.webpackChunkzalo_test || []).push([["main"], {
  // Session cipher shape: static encodeAES/decodeAES/getSecretKey.
  "cipher": function (module, exports) {
    var key = 'dGVzdC1zZXNzaW9uLWtleS0xMjM0NTY3ODkwYWJjZGVm';
    module.exports = {
      getSecretKey: function () { return key; },
      encodeAES: function (plain) { return btoa('ENC:' + plain); },
      decodeAES: function (cipher) { var s = atob(cipher); return s.indexOf('ENC:') === 0 ? s.slice(4) : null; }
    };
  },
  // API class shape: static encryptParam/decryptResp/_request.
  "api": function (module, exports, req) {
    function Api() {}
    Api.encryptParam = function (params, apiName) {
      return Promise.resolve({ params: { zcid: 'ZCIDZCIDZCIDZCIDZCIDZCIDZCIDZCID', enc_ver: 'v2', params: btoa('P:' + JSON.stringify(params)) }, enk: 'ENKENKENKENKENKENKENKENKENKENKEN' });
    };
    Api.decryptResp = function (enk, p) { return p.then(function (r) { return { data: JSON.parse(atob(r.data.data).slice(2)) }; }); };
    Api._request = function (isGet, target, data, config, cmdId) {
      return new Promise(function (resolve, reject) {
        var x = new XMLHttpRequest();
        x.open(isGet ? 'GET' : 'POST', target);
        x.setRequestHeader('Content-Type', 'application/x-www-form-urlencoded');
        x.onload = function () { resolve(JSON.parse(x.responseText)); };
        x.onerror = reject;
        x.send(data);
      });
    };
    exports.default = Api;
  },
  "entry": function (module, exports, req) {
    var cipher = req("cipher");
    var Api = req("api").default;
    var out = document.getElementById('out');
    var log = [];
    function done(k) { log.push(k); out.textContent = log.join(' '); }

    // 1. Session cipher + XHR, like a post-login API call.
    var plain = JSON.stringify({ toid: '1234567890123456789', message: 'hello from test' });
    var params = cipher.encodeAES(plain);
    Api._request(false, '/api/message/sms?zpw_ver=1&zpw_type=30', 'params=' + encodeURIComponent(params), {}, 1001).then(function (r) {
      var p = cipher.decodeAES(r.data);
      done('xhr:' + (p && JSON.parse(p).msgId));
    });

    // 2. ParamCipher, like getLoginInfo.
    Api.encryptParam({ imei: 'IMEI-TEST' }, 'getlogininfo').then(function (r) {
      return Api.decryptResp(r.enk, fetch('/api/login/getLoginInfo?params=' + encodeURIComponent(r.params.params)).then(function (x) { return x.json().then(function (j) { return { status: x.status, data: j }; }); }));
    }).then(function (r) { done('param:' + r.data.uid); });

    // 3. Websocket: AUTHEN key, then AES-GCM frames decrypted with crypto.subtle.
    var ws = new WebSocket('ws://' + location.host + '/ws?zpw_ver=1&zpw_type=30');
    ws.binaryType = 'arraybuffer';
    var key = null;
    function frame(cmd, sub, obj) {
      var body = new TextEncoder().encode(JSON.stringify(obj));
      var u = new Uint8Array(4 + body.length);
      u[0] = 1; u[1] = cmd & 255; u[2] = cmd >> 8; u[3] = sub; u.set(body, 4);
      return u.buffer;
    }
    ws.onmessage = function (ev) {
      var u = new Uint8Array(ev.data);
      var cmd = u[1] | (u[2] << 8);
      var env = JSON.parse(new TextDecoder().decode(u.subarray(4)));
      if (cmd === 1) {
        key = env.key;
        ws.send(frame(2, 1, { eventId: 1 }));
        done('ws-auth');
        return;
      }
      if (env.encrypt === 2 || env.encrypt === 3) {
        var blob = Uint8Array.from(atob(decodeURIComponent(env.data)), function (c) { return c.charCodeAt(0); });
        var alg = { name: 'AES-GCM', iv: blob.slice(0, 16), additionalData: blob.slice(16, 32), tagLength: 128 };
        var raw = Uint8Array.from(atob(key), function (c) { return c.charCodeAt(0); });
        crypto.subtle.importKey('raw', raw, alg, false, ['decrypt']).then(function (k) {
          return crypto.subtle.decrypt(alg, k, blob.slice(32));
        }).then(function (pt) {
          if (env.encrypt === 3) return new Uint8Array(pt);
          var s = new Blob([pt]).stream().pipeThrough(new DecompressionStream('deflate'));
          return new Response(s).arrayBuffer().then(function (b) { return new Uint8Array(b); });
        }).then(function (bytes) { done('ws-msg:' + cmd + ':' + JSON.parse(new TextDecoder().decode(bytes)).n); });
      }
    };

    // 4. A dedicated worker that uses crypto.subtle and fetch.
    var w = new Worker('worker.js');
    w.onmessage = function (ev) { done('worker:' + ev.data); };
    w.postMessage({ id: 1, method: 'ping', params: ['x'] });
  }
}, function (req) { req("entry"); }]);
