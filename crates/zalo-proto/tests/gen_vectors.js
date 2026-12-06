// Known-answer vector generator for zalo-proto tests (tests/js_vectors.rs).
// Run: node crates/zalo-proto/tests/gen_vectors.js  (no npm packages needed)
// Plain Node crypto/zlib re-implementation of the zca-js@7d514b9c recipes
// (src/utils.ts ParamsEncryptor, getSignKey, encodeAES/decodeAES, decodeEventData).
// crypto-js / pako are not installed, so CryptoJS AES-CBC(zero IV, PKCS7) is
// replaced by node aes-*-cbc and pako by node zlib (deterministic primitives,
// so the outputs are what the original code produces). AES-GCM uses node crypto
// with the 16-byte IV / 16-byte AAD layout that decodeEventData expects.
const crypto = require("node:crypto");
const zlib = require("node:zlib");

const md5 = (s) => crypto.createHash("md5").update(s, "utf8").digest("hex");
function cbc(keyBuf, msg) {
  const c = crypto.createCipheriv(`aes-${keyBuf.length * 8}-cbc`, keyBuf, Buffer.alloc(16));
  return Buffer.concat([c.update(msg, "utf8"), c.final()]);
}
function processStr(e) {
  const [t, n] = [...e].reduce((e, t, n) => (e[n % 2].push(t), e), [[], []]);
  return { even: t, odd: n };
}
// ParamsEncryptor.encodeAES(key, msg, "hex", true)
const zcidOf = (type, imei, ts) =>
  cbc(Buffer.from("3FC4F0D2AB50057BCE0D90D9187A22B1", "utf8"), `${type},${imei},${ts}`).toString("hex").toUpperCase();
function encryptKey(zcid, zcid_ext) {
  const n = md5(zcid_ext).toUpperCase();
  const { even: ne } = processStr(n);
  const { even: a, odd: s } = processStr(zcid);
  return ne.slice(0, 8).join("") + a.slice(0, 12).join("") + s.reverse().slice(0, 12).join("");
}
function getSignKey(type, params) {
  const n = Object.keys(params).sort();
  let a = "zsecure" + type;
  for (const k of n) a += params[k];
  return md5(a);
}

const out = {};
// ---- auth
const imei = "6c1f0b4e-3b1a-4d2e-9f00-1234567890ab-" + md5("Mozilla/5.0 zalor-test");
const ts = 1733400000000;
const zcid_ext = "9a3f1c2b7e";
for (const type of [23, 24, 25, 30]) out[`zcid_${type}`] = zcidOf(type, imei, ts);
const zcid = out.zcid_25;
const key = encryptKey(zcid, zcid_ext);
const payload = JSON.stringify({ computer_name: "zalor-host", imei, language: "vi", ts });
const params = cbc(Buffer.from(key, "utf8"), payload).toString("base64");
const query = { zcid, zcid_ext, enc_ver: "v2", params, type: 25, client_version: 698 };
Object.assign(out, { imei, ts, zcid_ext, encrypt_key: key, payload, params,
  signkey_getlogininfo: getSignKey("getlogininfo", query) });
// short zcid_ext & short imei edge case
out.zcid_short = zcidOf(24, "x", 1);
out.encrypt_key_short = encryptKey(out.zcid_short, "a1b2c3");
// getServerInfo signkey (plain params, numbers coerced by JS string concat)
const si = { imei, type: 25, client_version: 698, computer_name: "zalor-host", sp_mtn: -1, bkt: -1 };
out.signkey_getserverinfo = getSignKey("getserverinfo", si);
// ParamCipher response: server encrypts with the per-request key; percent-encode like a URL param
const loginResp = JSON.stringify({ uid: "1234567890123456789", zpw_enk: "AAECAwQFBgcICQoLDA0ODw==", zpw_ws: ["wss://ws1-msg.chat.zalo.me"] });
out.login_resp_plain = loginResp;
out.login_resp_enc = encodeURIComponent(cbc(Buffer.from(key, "utf8"), loginResp).toString("base64"));

// ---- session (zca-js encodeAES/decodeAES, key = base64 zpw_enk)
const enk16 = Buffer.from("000102030405060708090a0b0c0d0e0f", "hex").toString("base64");
const enk32 = Buffer.from("1f1e1d1c1b1a191817161514131211100f0e0d0c0b0a09080706050403020100", "hex").toString("base64");
const sp = JSON.stringify({ avatar_size: 160, imei });
out.enk16 = enk16; out.enk32 = enk32; out.session_plain = sp;
out.session_enc16 = cbc(Buffer.from(enk16, "base64"), sp).toString("base64");
out.session_enc32 = cbc(Buffer.from(enk32, "base64"), sp).toString("base64");
const inner = JSON.stringify({ error_code: 0, error_message: "Successful.", data: { uid: 1234567890123456789n.toString(), name: "Nguyễn Văn A" } });
out.session_inner = inner;
out.session_resp_body = JSON.stringify({ error_code: 0, error_message: "Successful.",
  data: encodeURIComponent(cbc(Buffer.from(enk16, "base64"), inner).toString("base64")) });

// ---- websocket (decodeEventData)
const gcmKeyRaw = Buffer.from("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff", "hex");
const gcmKey = gcmKeyRaw.toString("base64");
const iv = Buffer.from("a0a1a2a3a4a5a6a7a8a9aaabacadaeaf", "hex");
const aad = Buffer.from("b0b1b2b3b4b5b6b7b8b9babbbcbdbebf", "hex");
function gcm(keyRaw, pt) {
  const c = crypto.createCipheriv(`aes-${keyRaw.length * 8}-gcm`, keyRaw, iv, { authTagLength: 16 });
  c.setAAD(aad);
  const ct = Buffer.concat([c.update(pt), c.final()]);
  return Buffer.concat([iv, aad, ct, c.getAuthTag()]);
}
const ev = JSON.stringify({ data: { msgs: [{ msgId: "7000000000000000001", content: "xin chào" }] } });
out.ws_key = gcmKey; out.ws_event = ev;
out.ws_enc1 = zlib.deflateSync(Buffer.from(ev)).toString("base64");
out.ws_enc1_gzip = zlib.gzipSync(Buffer.from(ev)).toString("base64");
out.ws_enc2 = encodeURIComponent(gcm(gcmKeyRaw, zlib.deflateSync(Buffer.from(ev))).toString("base64"));
out.ws_enc2_gzip = encodeURIComponent(gcm(gcmKeyRaw, zlib.gzipSync(Buffer.from(ev))).toString("base64"));
out.ws_enc3 = encodeURIComponent(gcm(gcmKeyRaw, Buffer.from(ev)).toString("base64"));
const k128 = gcmKeyRaw.subarray(0, 16);
out.ws_key128 = k128.toString("base64");
out.ws_enc3_128 = encodeURIComponent(gcm(k128, Buffer.from(ev)).toString("base64"));
// zca-js sendWs framing: setUint8(0,ver); setInt32(1,cmd,LE); setInt8(3,sub)
function frame(version, cmd, sub, obj) {
  const enc = new TextEncoder().encode(JSON.stringify(obj));
  const d = new DataView(Buffer.alloc(4 + enc.length).buffer);
  d.setUint8(0, version); d.setInt32(1, cmd, true); d.setInt8(3, sub);
  enc.forEach((e, i) => d.setUint8(4 + i, e));
  return Buffer.from(d.buffer).toString("hex");
}
out.frame_ping = frame(1, 2, 1, { eventId: 1733400000000 });
out.frame_auth = frame(1, 1, 1, { key: gcmKey, encrypt: 0, error_code: 0, data: { ctrl_qCmds: [] } });
out.frame_push = frame(1, 501, 0, { encrypt: 2, data: out.ws_enc2 });
console.log(JSON.stringify(out, null, 1));
