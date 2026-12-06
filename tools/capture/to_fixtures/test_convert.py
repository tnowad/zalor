"""Tests for the capture converter, on synthetic data only.

Run: python3 -m unittest discover -s tools/capture/to_fixtures -p 'test_*.py'
"""

from __future__ import annotations

import base64
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import convert as C  # noqa: E402

KEY = "q83vEjRWeJASNFZ4kBI0Vg=="
SEK = "SEK-SECRET-COOKIE-0001"
PHONE = "84901234567"
UID = "7712345678901234567"
TEXT = "hello from the throwaway account"
WS_KEY = base64.b64encode(bytes(range(32))).decode()
VIEWER_KEY = "vk1.SyntheticViewerKey-0001"
PUBLIC_IP = "203.0.113.77"
AVATAR = "https://s120-ava-talk.zadn.vn/a/b/c/d/0f1e2d3c4b5a69788796a5b4c3d2e1f0.jpg"
HOME_HREF = "file:///home/synthetic-user/Projects/zalo-for-linux/app/pc-dist/login.html"


def b64(b: bytes) -> dict:
    return {"$b64": base64.b64encode(b).decode(), "len": len(b)}


def frame(cmd: int, sub: int, payload: dict) -> tuple[dict, str]:
    text = json.dumps(payload, separators=(",", ":"))
    raw = bytes([1, cmd & 0xFF, cmd >> 8, sub]) + text.encode()
    return b64(raw), text


def synthetic_events() -> list[dict]:
    ev: list[dict] = []
    t = [1_000.0]

    def add(kind: str, ctx: str = "login", **f):
        t[0] += 1
        ev.append({"v": 1, "t": t[0], "seq": len(ev) + 1, "ctx": ctx, "kind": kind, **f})
        return len(ev)

    add("capture.start", source="page", mode="X", href=HOME_HREF)
    add("wasm.instantiate", module="trusted_device_protocol", url=HOME_HREF.replace("login.html", "x_bg.wasm"), exports=[])
    add("http.response", id="x9", status=200, body_text=json.dumps({"error_code": 0, "data": {
        "zcloud": {"viewer_key": VIEWER_KEY}, "public_ip": PUBLIC_IP,
        "profile": {"avatar": AVATAR, "time": 1733400000}}}))
    add("api.request", method="GET", cmd_id=11133, url="https://wpa.chat.zalo.me/api/login/reqqr")
    ep = add("api.encrypt_param", api_name="reqqr", plain={"language": "vi", "imei": "IMEI-ABC", "computer_name": "host"},
             sent={"zcid": "ZCIDHEX", "zcid_ext": "ab12cd", "enc_ver": "v2", "params": "PCIPHER+/==", "type": 25,
                   "client_version": 698, "signkey": "abcdef"}, enk="ENCRYPTKEY32CHARSXXXXXXXXXXXXXXX")
    add("login.step", source="http", step="reqqr", id="x1", path="/api/login/reqqr")
    add("http.request", id="x1", method="GET", url="https://wpa.chat.zalo.me/api/login/reqqr?zpw_ver=698&params=PCIPHER%2B%2F%3D%3D",
        host="wpa.chat.zalo.me", path="/api/login/reqqr", query=[["zpw_ver", "698"], ["params", "PCIPHER+/=="]],
        headers={}, body=None, encrypt_param_seq=ep)
    add("http.response", id="x1", status=200, body_text=json.dumps({"error_code": 0, "data": "RESPCIPHER"}))
    add("api.decrypt_resp", enk="ENCRYPTKEY32CHARSXXXXXXXXXXXXXXX", cipher="RESPCIPHER", status=200,
        envelope={"error_code": 0, "data": "RESPCIPHER"},
        plain={"error_code": 0, "data": {"chk_wait_scan": "https://wpa.chat.zalo.me/api/login/waitingScan?x=1", "token_id": "TOK"}})
    add("worker.call", wid="w1", rpc_id=1, method="generateLinkingQR", params=[b64(b"\x01pubkey"), None, 1, 1733400000000, 2, None])
    add("worker.result", wid="w1", rpc_id=1, method="generateLinkingQR", result="QRSTRING", ms=3)
    add("login.step", source="http", step="wait_scan", id="x2", path="/api/login/waitingScan")
    add("di.call", ctx="index", service="trust-protocol", fn="verifyDeviceList", args=[b64(b"list")], result={"isTrusted": True})
    add("wasm.call", ctx="trust-worker", module="trusted_device_protocol", export="zprotoTrustGenerateLinkingQr",
        argv=[1000, 2000, 7], **{"in": [{"arg": 1, "ptr": 2000, "len": 7, "bytes": b64(b"\x01pubkey")}]},
        retptr={"words": [3000, 2, 0, 0], "bytes": b64(b"\xaa\xbb")})
    enc = add("session.encode_aes", ctx="index", plain=json.dumps({"toid": UID, "message": TEXT, "imei": "IMEI-ABC"}),
              cipher="SESSIONCT+==", key=KEY)
    add("api.request", ctx="index", method="POST", cmd_id=11101, url="https://tt-chat2-wpa.chat.zalo.me/api/message/sms?zpw_ver=698")
    add("http.request", ctx="index", id="x3", method="POST", url="https://tt-chat2-wpa.chat.zalo.me/api/message/sms?zpw_ver=698",
        host="tt-chat2-wpa.chat.zalo.me", path="/api/message/sms", query=[["zpw_ver", "698"]],
        headers={"Content-Type": "application/x-www-form-urlencoded"},
        body={"type": "text", "body_text": "params=SESSIONCT%2B%3D%3D", "form": [["params", "SESSIONCT+=="]]}, plain_seq=enc)
    add("http.response", ctx="index", id="x3", status=200, body_text=json.dumps({"error_code": 0, "data": "SMSRESPCT"}))
    add("session.decode_aes", ctx="index", cipher="SMSRESPCT", plain=json.dumps({"msgId": UID, "phone": PHONE}), key=KEY, response_id="x3")
    auth_raw, auth_text = frame(1, 1, {"error_code": 0, "key": WS_KEY, "encrypt": 0, "data": {"zpw_sek": SEK}})
    add("ws.recv", ctx="shared-worker", sock="s1", dir="in", frame=1, len=len(auth_text) + 4, raw=auth_raw,
        header={"version": 1, "cmd": 1, "subCmd": 1}, payload_text=auth_text,
        decoded={"ok": True, "stage": "no-data", "encrypt": 0, "has_key": True})
    msg_raw, msg_text = frame(501, 1, {"error_code": 0, "encrypt": 2, "data": "GCMDATA"})
    add("ws.recv", ctx="shared-worker", sock="s1", dir="in", frame=2, len=len(msg_text) + 4, raw=msg_raw,
        header={"version": 1, "cmd": 501, "subCmd": 1}, payload_text=msg_text,
        decoded={"ok": True, "stage": "decoded", "encrypt": 2, "codec": "deflate", "iv_hex": "00" * 16, "aad_hex": "11" * 16,
                 "decoded_text": json.dumps({"data": {"msgs": [{"content": TEXT, "uidFrom": UID}]}})})
    ping_raw, ping_text = frame(2, 1, {"eventId": 1733400000000})
    add("ws.send", ctx="shared-worker", sock="s1", dir="out", len=len(ping_text) + 4, raw=ping_raw,
        header={"version": 1, "cmd": 2, "subCmd": 1}, payload_text=ping_text)
    return ev


def write_session(root: Path, name: str, mode: str, events: list[dict]) -> Path:
    d = root / name
    d.mkdir(parents=True)
    (d / "meta.json").write_text(json.dumps({"schema": 1, "mode": mode}))
    by_ctx: dict[str, list[dict]] = {}
    for e in events:
        e = dict(e)
        if e["kind"] == "capture.start":
            e["mode"] = mode
        by_ctx.setdefault(e["ctx"], []).append(e)
    for ctx, evs in by_ctx.items():
        (d / f"{ctx}-1.jsonl").write_text("".join(json.dumps(e) + "\n" for e in evs))
    return d


def fake_repo(root: Path) -> Path:
    repo = root / "repo"
    for c in ("zalo-proto", "zalo-client"):
        (repo / "crates" / c).mkdir(parents=True)
    return repo


def read_jsonl(p: Path) -> list[dict]:
    return [json.loads(l) for l in p.read_text().splitlines() if l.strip()]


class ConvertRaw(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.repo = fake_repo(self.tmp)
        self.session = write_session(self.tmp / "cap", "20261206-raw", "raw", synthetic_events())

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_raw_requires_allow_secrets(self):
        with self.assertRaises(C.CaptureError):
            C.convert(self.session, self.repo)
        self.assertFalse((self.repo / "crates" / "zalo-proto" / "tests").exists())

    def test_raw_vectors(self):
        s = C.convert(self.session, self.repo, allow_secrets=True)
        out = self.repo / "crates" / "zalo-proto" / "tests" / "fixtures" / "captured" / "20261206-raw"
        sc = read_jsonl(out / "session_cipher.jsonl")
        self.assertEqual({r["op"] for r in sc}, {"encrypt", "decrypt"})
        enc = next(r for r in sc if r["op"] == "encrypt")
        self.assertEqual(enc["key_b64"], KEY)
        self.assertEqual(enc["ciphertext_b64"], "SESSIONCT+==")
        pc = read_jsonl(out / "param_cipher.jsonl")[0]
        self.assertEqual(pc["api_name"], "reqqr")
        self.assertEqual(pc["plaintext_json"], '{"language":"vi","imei":"IMEI-ABC","computer_name":"host"}')
        self.assertEqual(pc["encrypted_params"], "PCIPHER+/==")
        self.assertEqual(pc["zcid_ext"], "ab12cd")
        resp = read_jsonl(out / "param_cipher_responses.jsonl")[0]
        self.assertEqual(resp["ciphertext"], "RESPCIPHER")
        frames = read_jsonl(out / "ws_frames.jsonl")
        self.assertEqual(frames[0]["header_hex"], "01010001")
        self.assertEqual(frames[1]["cmd"], 501)
        self.assertEqual(frames[1]["cipher_key_b64"], WS_KEY)
        self.assertEqual(frames[2]["header_hex"], "01020001")
        self.assertIn(TEXT, frames[1]["decoded_text"])
        wasm = read_jsonl(out / "wasm_calls.jsonl")[0]
        self.assertEqual(wasm["in"][0]["bytes"]["hex"], b"\x01pubkey".hex())
        self.assertEqual(wasm["retptr"]["bytes"]["hex"], "aabb")
        api = read_jsonl(out / "wasm_api_calls.jsonl")
        self.assertEqual(api[0]["fn"], "generateLinkingQR")
        self.assertEqual(api[0]["result"], "QRSTRING")
        self.assertEqual(api[0]["args"][0]["hex"], b"\x01pubkey".hex())
        mode = stat.S_IMODE(os.stat(out / "session_cipher.jsonl").st_mode)
        self.assertEqual(mode, 0o600)
        man = json.loads((out / "manifest.json").read_text())
        self.assertTrue(man["contains_secrets"])
        self.assertEqual(s["mode"], "raw")

    def test_http_linking_and_login_flow(self):
        C.convert(self.session, self.repo, allow_secrets=True)
        out = self.repo / "crates" / "zalo-client" / "tests" / "fixtures" / "captured" / "20261206-raw"
        http = read_jsonl(out / "http_exchanges.jsonl")
        reqqr = next(h for h in http if h["path"] == "/api/login/reqqr")
        self.assertEqual(reqqr["cmd_id"], 11133)
        self.assertEqual(reqqr["cipher"], "param")
        self.assertEqual(reqqr["request_plain"]["language"], "vi")
        self.assertEqual(reqqr["response_plain"]["data"]["token_id"], "TOK")
        sms = next(h for h in http if h["path"] == "/api/message/sms")
        self.assertEqual(sms["cmd_id"], 11101)
        self.assertEqual(sms["cipher"], "session")
        self.assertEqual(sms["request_plain"]["message"], TEXT)
        self.assertEqual(sms["response_plain"]["msgId"], UID)
        self.assertEqual(sms["form_keys"], ["params"])
        flow = json.loads((out / "login_flow.json").read_text())
        steps = [(s["source"], s["step"]) for s in flow]
        self.assertEqual(steps[:5], [("param-cipher", "reqqr"), ("http", "reqqr"), ("trust-worker", "generateLinkingQR"),
                                     ("http", "wait_scan"), ("di:trust-protocol", "verifyDeviceList")])
        self.assertEqual(flow[1]["error_code"], 0)
        self.assertEqual(flow[0]["t_ms"], 0)

    def test_refuses_to_overwrite(self):
        C.convert(self.session, self.repo, allow_secrets=True)
        with self.assertRaises(C.CaptureError):
            C.convert(self.session, self.repo, allow_secrets=True)
        C.convert(self.session, self.repo, allow_secrets=True, force=True)

    def test_dry_run_writes_nothing(self):
        s = C.convert(self.session, self.repo, allow_secrets=True, dry_run=True)
        self.assertFalse((self.repo / "crates" / "zalo-proto" / "tests").exists())
        self.assertIn("session_cipher.jsonl", next(iter(s["dirs"].values())))

    def test_missing_crate(self):
        with self.assertRaises(C.CaptureError):
            C.convert(self.session, self.repo, allow_secrets=True, proto_crate="nope")

    def test_scan_finds_raw_secrets(self):
        report = C.scan_paths([self.session], [SEK, PHONE])
        joined = "\n".join(report)
        self.assertIn("contains needle", joined)
        self.assertIn("phone-number-like", joined)


def node_redact(session_raw: Path, out_root: Path) -> Path | None:
    """Push the raw synthetic events through the real JS sink (redact mode)."""
    node = shutil.which("node")
    if not node:
        return None
    script = r"""
const fs = require('fs'), path = require('path'), crypto = require('crypto');
const [libDir, inDir, outBase] = process.argv.slice(1);
const redact = require(path.join(libDir, 'redact.js'));
const sinkLib = require(path.join(libDir, 'sink-preload.js'));
const config = sinkLib.resolveConfig({ env: { ZALOR_CAPTURE: '1', ZALOR_CAPTURE_DIR: outBase, ZALOR_CAPTURE_SESSION: 'redacted' }, fs, os: require('os'), path, ppid: 1 });
for (const f of fs.readdirSync(inDir).filter((f) => f.endsWith('.jsonl'))) {
  const s = sinkLib.createSink({ config, page: f.replace(/-1\.jsonl$/, ''), pid: 1, deps: { fs, path, crypto, redact } });
  s.write(fs.readFileSync(path.join(inDir, f), 'utf8'));
  s.close();
}
"""
    subprocess.run([node, "-e", script, str(HERE.parent / "lib"), str(session_raw), str(out_root)], check=True)
    return out_root / "redacted"


NEW_CATEGORIES = ("IP address", "avatar / profile image URL", "home directory path")


class ScanCategories(unittest.TestCase):
    """Leaks found by the 2026-12-06 audit; scan must keep catching them."""

    def test_flags_each_category(self):
        v = {"href": HOME_HREF, "plain": {"data": {
            "zfamily": {"viewer_key": VIEWER_KEY}, "public_ip": PUBLIC_IP, "note": "from 2001:db8::7",
            "avatar": AVATAR, "profile": {"cover": "https://cover.zdn.vn/u/1/x.jpg"}, "zcid_ext": "ab12cd3",
            "auth_ext_info": {"some_token": "t"}}}}
        found = {(p, why) for p, why in C.scan_value(v, [])}
        self.assertIn(("plain.data.zfamily.viewer_key", "unredacted value under a secret key"), found)
        self.assertIn(("plain.data.zcid_ext", "unredacted value under a secret key"), found)
        self.assertIn(("plain.data.auth_ext_info.some_token", "unredacted value under a secret key"), found)
        self.assertIn(("plain.data.public_ip", "IP address"), found)
        self.assertIn(("plain.data.note", "IP address"), found)
        self.assertIn(("plain.data.avatar", "avatar / profile image URL"), found)
        self.assertIn(("plain.data.profile.cover", "avatar / profile image URL"), found)
        self.assertIn(("href", "home directory path (OS user name)"), found)

    def test_redacted_forms_are_not_flagged(self):
        v = {"href": "file://~/Projects/zalo-for-linux/app/pc-dist/login.html", "ua": "ZaloPC-linux-25v698 Chrome/130.0.0.0",
             "t": "12:30:45", "ver": "26.11.20", "has_key": "true", "host": "127.0.0.1:8080", "ctx": "[::1]:9", "any": "0.0.0.0",
             "avatar": "https://s120-ava-talk.zadn.vn/<redacted:media:0123456789ab>",
             "public_ip": "<redacted:ip:0123456789ab>", "viewer_key": "<redacted:secret:0123456789ab>"}
        self.assertEqual(C.scan_value(v, []), [])

    def test_json_in_string(self):
        v = {"body_text": json.dumps({"data": {"viewer_key": VIEWER_KEY, "public_ip": PUBLIC_IP}})}
        whys = {why for _, why in C.scan_value(v, [])}
        self.assertIn("IP address", whys)
        self.assertIn("unredacted value under a secret key", whys)


UID = "7712345678901234567"
GRID = "6612345678901234569"
GLOBAL_ID = "AB12CD34EF56GH78IJ90KL12MN34OP56"


class ScanIdsAndPersonalFields(unittest.TestCase):
    """Leaks of the web-1 audit that the old scan missed (ids as keys, id lists,
    birthdays, status text, deviceName), and its false positives."""

    def test_id_shaped_keys(self):
        plain = json.dumps({"data": {"profiles": {UID: {"zaloName": "x"}}, "gridVerMap": {GRID: 1},
                                     "data": {GLOBAL_ID: "<redacted:id:0123456789ab>"}}})
        found = {(p, why) for p, why in C.scan_value({"plain": plain}, [])}
        self.assertIn((f"plain<json>data.profiles.{UID}", "id-shaped object key"), found)
        self.assertIn((f"plain<json>data.gridVerMap.{GRID}", "id-shaped object key"), found)
        self.assertIn((f"plain<json>data.data.{GLOBAL_ID}", "id-shaped object key"), found)

    def test_numeric_ids_in_id_contexts(self):
        v = {"body_text": json.dumps({"data": {"chatUid": UID}}),
             "plain": {"friend_pversion_map": [UID + "_3"], "adminIds": [int(UID[:15])], "gid": int(GRID[:15]),
                       "data": {"chatEntries": [{"id": UID}], "items": [{"id": UID}]},
                       "gid_map": {"<redacted:id:0123456789ab>": UID, GLOBAL_ID: "<redacted:id:0123456789ab>"}}}
        found = {(p, why) for p, why in C.scan_value(v, [])}
        for p in ("plain.gid_map.<redacted:id:0123456789ab>", "body_text<json>data.chatUid", "plain.friend_pversion_map[0]", "plain.adminIds[0]", "plain.gid",
                  "plain.data.chatEntries[0].id", "plain.data.items[0].id"):
            self.assertIn((p, "numeric id"), found, p)

    def test_personal_fields(self):
        v = {"plain": {"data": [{"status": "Goi toi nhe", "sdob": "01/02/1990", "dob": 631152000}]},
             "payload_text": json.dumps({"data": {"deviceName": "Chrome on Linux"}})}
        found = {(p, why) for p, why in C.scan_value(v, [])}
        self.assertIn(("plain.data[0].status", "status text"), found)
        self.assertIn(("plain.data[0].sdob", "birthday"), found)
        self.assertIn(("plain.data[0].dob", "birthday"), found)
        self.assertIn(("payload_text<json>data.deviceName", "device name"), found)

    def test_redacted_and_benign_forms_are_quiet(self):
        v = {
            "plain": {"profiles": {"<redacted:id:0123456789ab>": {"id": "<redacted:id:0123456789ab>", "status": "<redacted:text:len=4:0123456789ab>",
                                                                   "sdob": "<redacted:dob:0123456789ab>", "dob": "<redacted:dob:0123456789ab>"}},
                      "friend_pversion_map": ["<redacted:id:0123456789ab>_3"], "queueStatus": {"603_0": 1}, "retries": {"1000": 2},
                      "msgs": [{"id": "1234567890123", "msgId": "1234567890123"}], "state": {"status": "pending", "code": 3}, "dob": 0},
            "status": 200,
            "payload_text": json.dumps({"data": {"deviceName": "<redacted:name:0123456789ab>"}}),
        }
        self.assertEqual(C.scan_value(v, []), [])

    def test_hex_digit_runs_are_not_phone_numbers(self):
        # Random HMACs and GCM IV/AAD hex: digit runs inside hex made the web e2e test flaky.
        v = {"raw": {"$redacted": "bytes", "len": 9, "head": "01010001", "hmac": "0901234567ab"},
             "output": {"$redacted": "bytes", "len": 9, "hmac": "849012345678"},
             "aad_hex": "ab09012345678cdeab09012345678cde", "note": "x0901234567y"}
        self.assertEqual(C.scan_value(v, []), [])
        self.assertIn("phone-number-like string", {why for _, why in C.scan_value({"t": "call 0901234567."}, [])})

    def test_cdn_urls_are_not_blobs_but_url_tokens_are(self):
        quiet = {"thumbImg": "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=12345&size=130",
                 "url": "https://zalo-chat-static.zadn.vn/v1/fonts/roboto/latin/regular/subset/web/file.woff2",
                 "help": "https://zalo.me/blog/huong-dan-cach-nang-cap-tin-nhan-ma-hoa-dau-cuoi-tren-zalo-pc-moi-nhat",
                 "font": "https://zalo-chat-static.zadn.vn/v1/fonts/roboto-regular-latin-subset-webfont-normal.8f12e4b6c3a1d9e0f7b2.woff2"}
        self.assertEqual(C.scan_value(quiet, []), [])
        loud = {"url": "https://transfersync.zaloapp.com/api/" + "Q" * 20 + "z9" * 15 + "/download"}
        self.assertIn("long base64/hex blob", {why for _, why in C.scan_value(loud, [])})


class ConvertRedacted(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.repo = fake_repo(self.tmp)
        raw = write_session(self.tmp / "cap", "src", "raw", synthetic_events())
        self.session = node_redact(raw, self.tmp / "redacted-base")
        if self.session is None:
            self.skipTest("node not available")

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_redacted_capture_has_no_secrets(self):
        report = C.scan_paths([self.session], [KEY, SEK, PHONE, UID, TEXT, WS_KEY, "IMEI-ABC", VIEWER_KEY, PUBLIC_IP, AVATAR, "synthetic-user"])
        self.assertEqual([r for r in report if "needle" in r or "secret key" in r], [])
        self.assertEqual([r for r in report if any(c in r for c in NEW_CATEGORIES)], [])

    def test_raw_capture_is_flagged_for_new_categories(self):
        raw = self.tmp / "cap" / "src"
        report = "\n".join(C.scan_paths([raw], []))
        for c in NEW_CATEGORIES:
            self.assertIn(c, report)
        self.assertIn("viewer_key: unredacted value under a secret key", report)

    def test_redacted_convert_skips_secret_vectors(self):
        s = C.convert(self.session, self.repo)
        self.assertEqual(s["mode"], "redact")
        proto = self.repo / "crates" / "zalo-proto" / "tests" / "fixtures" / "captured" / "redacted"
        names = sorted(p.name for p in proto.iterdir())
        self.assertEqual(names, ["manifest.json", "wasm_api_calls.jsonl", "wasm_calls.jsonl", "ws_headers.jsonl"])
        heads = read_jsonl(proto / "ws_headers.jsonl")
        self.assertEqual([h["header_hex"] for h in heads], ["01010001", "01f50101", "01020001"])
        self.assertEqual(heads[1]["cmd"], 501)
        self.assertTrue(heads[1]["decode_ok"])
        client = self.repo / "crates" / "zalo-client" / "tests" / "fixtures" / "captured" / "redacted"
        http = read_jsonl(client / "http_exchanges.jsonl")
        sms = next(h for h in http if h["path"] == "/api/message/sms")
        self.assertEqual(sms["cipher"], "session")
        self.assertRegex(sms["request_plain"]["message"], r"^<redacted:text:len=32:")
        self.assertRegex(sms["request_plain"]["toid"], r"^<redacted:id:")
        self.assertEqual(stat.S_IMODE(os.stat(client / "http_exchanges.jsonl").st_mode), 0o644)
        for f in list(proto.iterdir()) + list(client.iterdir()):
            text = f.read_text()
            for secret in (KEY, SEK, PHONE, UID, TEXT, WS_KEY, "IMEI-ABC"):
                self.assertNotIn(secret, text, f"{f.name} leaks {secret[:6]}")
        self.assertEqual(C.scan_paths([proto, client], [KEY, SEK, PHONE, UID, TEXT]), [])


class Helpers(unittest.TestCase):
    def test_js_json_matches_json_stringify(self):
        self.assertEqual(C.js_json({"b": 1, "a": "é/x", "c": [True, None]}), '{"b":1,"a":"é/x","c":[true,null]}')

    def test_b64_to_hex(self):
        self.assertEqual(C.b64_to_hex({"x": [{"$b64": "AQI=", "len": 2}]}), {"x": [{"hex": "0102", "len": 2}]})

    def test_unknown_mode_is_treated_as_raw(self):
        tmp = Path(tempfile.mkdtemp())
        try:
            d = tmp / "s"
            d.mkdir()
            (d / "a-1.jsonl").write_text(json.dumps({"v": 1, "t": 1, "kind": "x"}) + "\n")
            meta, _ = C.load_session(d)
            self.assertEqual(meta["mode"], "raw")
        finally:
            shutil.rmtree(tmp)


if __name__ == "__main__":
    unittest.main()
