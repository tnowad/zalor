self.onmessage = function (ev) {
  var key = new Uint8Array(16).fill(7);
  var iv = new Uint8Array(12).fill(1);
  crypto.subtle.importKey('raw', key, { name: 'AES-GCM' }, false, ['encrypt', 'decrypt']).then(function (k) {
    return crypto.subtle.encrypt({ name: 'AES-GCM', iv: iv }, k, new TextEncoder().encode('{"worker":"secret plaintext"}')).then(function (ct) {
      return crypto.subtle.decrypt({ name: 'AES-GCM', iv: iv }, k, ct);
    });
  }).then(function () {
    return fetch('/api/worker/echo?zpw_type=30').then(function (r) { return r.json(); });
  }).then(function (j) {
    self.postMessage({ id: ev.data.id, result: j.ok });
  });
};
