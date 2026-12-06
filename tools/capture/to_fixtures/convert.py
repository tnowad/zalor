"""Turn a zalor capture session into test-vector files, and scan files for leaks.

Input: a session directory written by the capture sink
(~/.local/share/zalor-capture/<session>/: meta.json + <page>-<pid>.jsonl).

Output (only when the user runs `convert`):
  crates/<proto-crate>/tests/fixtures/captured/<name>/
      ws_headers.jsonl            header parse + decode status per frame (both modes)
      ws_frames.jsonl             raw frames, AUTHEN key, decoded payload (raw only)
      session_cipher.jsonl        zpw_enk AES-CBC known-answer pairs (raw only)
      param_cipher.jsonl          ParamCipher (encrypt_ver v2) requests (raw only)
      param_cipher_responses.jsonl  ParamCipher response decrypts (raw only)
      wasm_calls.jsonl            raw wasm export calls (bytes as hex in raw mode)
      wasm_api_calls.jsonl        TrustProtocol / sync2-proto calls with arguments
      manifest.json
  crates/<client-crate>/tests/fixtures/captured/<name>/
      http_exchanges.jsonl        request/response pairs with plaintext and commandId
      login_flow.json             ordered login / QR steps
      manifest.json

Standard library only. Never touches the network.
"""

from __future__ import annotations

import base64
import ipaddress
import json
import os
import re
import sys
from pathlib import Path
from typing import Any, Iterable
from urllib.parse import urlsplit

SCHEMA = 1
PLACEHOLDER_RE = re.compile(r"^<redacted:[a-z]+(?::len=\d+)?:[0-9a-f]{12}>$")
PLACEHOLDER_ANY_RE = re.compile(r"<redacted:[a-z]+(?::len=\d+)?:[0-9a-f]{12}>")
WASM_SERVICES = {"sync2-proto", "trust-protocol", "linking-trust-service"}
LOGIN_SERVICES = {"key_sync", "trust-protocol", "linking-trust-service"}


class CaptureError(Exception):
    pass


# --------------------------------------------------------------------- loading


def load_session(session_dir: Path) -> tuple[dict, list[dict]]:
    if not session_dir.is_dir():
        raise CaptureError(f"not a directory: {session_dir}")
    meta_file = session_dir / "meta.json"
    meta = json.loads(meta_file.read_text("utf-8")) if meta_file.exists() else {}
    events: list[dict] = []
    files = sorted(session_dir.glob("*.jsonl"))
    if not files:
        raise CaptureError(f"no *.jsonl files in {session_dir}")
    for f in files:
        with f.open("r", encoding="utf-8") as fh:
            for lineno, line in enumerate(fh, 1):
                line = line.strip()
                if not line:
                    continue
                try:
                    ev = json.loads(line)
                except json.JSONDecodeError as e:
                    raise CaptureError(f"{f.name}:{lineno}: bad JSON: {e}") from e
                if not isinstance(ev, dict):
                    continue
                ev["_file"] = f.stem
                ev["_line"] = lineno
                events.append(ev)
    events.sort(key=lambda e: (float(e.get("t") or 0), e["_file"], int(e.get("seq") or 0), e["_line"]))
    modes = {e.get("mode") for e in events if e.get("kind") == "capture.start" and e.get("mode")}
    mode = meta.get("mode") or (modes.pop() if len(modes) == 1 else None)
    if len(modes) > 1:
        raise CaptureError(f"mixed capture modes in one session: {sorted(modes)}")
    # Unknown mode is treated as raw: the safe assumption for gating.
    meta["mode"] = mode or "raw"
    return meta, events


# --------------------------------------------------------------------- helpers


def b64_to_hex(v: Any) -> Any:
    """{$b64,len} -> {"hex": ...}; placeholders and other values pass through."""
    if isinstance(v, dict):
        if "$b64" in v:
            out = {"hex": base64.b64decode(v["$b64"]).hex(), "len": v.get("len")}
            if v.get("truncated"):
                out["truncated"] = True
            return out
        return {k: b64_to_hex(x) for k, x in v.items()}
    if isinstance(v, list):
        return [b64_to_hex(x) for x in v]
    return v


def bytes_of(v: Any) -> bytes | None:
    if isinstance(v, dict) and "$b64" in v:
        return base64.b64decode(v["$b64"])
    return None


def parse_json_text(s: Any) -> Any:
    if not isinstance(s, str):
        return s
    t = s.strip()
    if t[:1] in "{[":
        try:
            return json.loads(t)
        except json.JSONDecodeError:
            return s
    return s


def js_json(v: Any) -> str:
    """JSON.stringify-compatible text for plain data (insertion order, no spaces)."""
    return json.dumps(v, separators=(",", ":"), ensure_ascii=False)


def query_value(pairs: Any, name: str) -> Any:
    if isinstance(pairs, list):
        for p in pairs:
            if isinstance(p, list) and len(p) == 2 and p[0] == name:
                return p[1]
    return None


def by_kind(events: list[dict], *kinds: str) -> list[dict]:
    return [e for e in events if e.get("kind") in kinds]


def index_by(events: Iterable[dict], key: str) -> dict:
    return {(e["_file"], e.get(key)): e for e in events if e.get(key) is not None}


# -------------------------------------------------------------------- builders


def build_ws(events: list[dict], raw: bool) -> tuple[list[dict], list[dict]]:
    headers: list[dict] = []
    frames: list[dict] = []
    keys: dict[tuple, str] = {}
    for e in by_kind(events, "ws.send", "ws.recv"):
        sock = f'{e["_file"]}:{e.get("sock")}'
        h = e.get("header") or {}
        raw_field = e.get("raw")
        raw_bytes = bytes_of(raw_field)
        head_hex = raw_bytes[:4].hex() if raw_bytes is not None else (raw_field or {}).get("head")
        decoded = e.get("decoded") or {}
        hrec = {
            "dir": e.get("dir"), "sock": sock, "frame": e.get("frame"), "len": e.get("len"),
            "header_hex": head_hex, "version": h.get("version"), "cmd": h.get("cmd"), "sub_cmd": h.get("subCmd"),
        }
        if e["kind"] == "ws.recv":
            hrec.update({
                "encrypt": decoded.get("encrypt"), "decode_ok": decoded.get("ok"), "decode_stage": decoded.get("stage"),
                "codec": decoded.get("codec"), "decode_error": decoded.get("error"),
            })
        headers.append(hrec)
        if not raw:
            continue
        payload = e.get("payload_text")
        if h.get("cmd") == 1 and isinstance(payload, str):
            env = parse_json_text(payload)
            if isinstance(env, dict) and isinstance(env.get("key"), str):
                keys[(e["_file"], e.get("sock"))] = env["key"]
        frec = dict(hrec)
        frec.update({
            "raw_hex": raw_bytes.hex() if raw_bytes is not None else None,
            "payload_text": payload,
            "cipher_key_b64": keys.get((e["_file"], e.get("sock"))),
            "iv_hex": decoded.get("iv_hex"), "aad_hex": decoded.get("aad_hex"),
            "decoded_text": decoded.get("decoded_text"),
        })
        frames.append(frec)
    return headers, frames


def build_session_cipher(events: list[dict]) -> list[dict]:
    out, seen = [], set()
    for e in by_kind(events, "session.encode_aes", "session.decode_aes"):
        op = "encrypt" if e["kind"] == "session.encode_aes" else "decrypt"
        ct, pt, key = e.get("cipher"), e.get("plain"), e.get("key")
        if not (isinstance(ct, str) and isinstance(pt, str) and isinstance(key, str)):
            continue
        if (op, ct) in seen:
            continue
        seen.add((op, ct))
        out.append({"op": op, "key_b64": key, "plaintext": pt, "ciphertext_b64": ct, "ctx": e.get("ctx")})
    return out


def build_param_cipher(events: list[dict]) -> tuple[list[dict], list[dict]]:
    reqs, resps = [], []
    for e in by_kind(events, "api.encrypt_param"):
        sent = e.get("sent")
        if not isinstance(sent, dict) or e.get("error"):
            continue
        plain = e.get("plain")
        reqs.append({
            "api_name": e.get("api_name"),
            "plain": plain,
            "plaintext_json": js_json(plain),
            "encrypt_key": e.get("enk"),
            "zcid": sent.get("zcid"), "zcid_ext": sent.get("zcid_ext"), "enc_ver": sent.get("enc_ver"),
            "encrypted_params": sent.get("params"), "type": sent.get("type"),
            "client_version": sent.get("client_version"), "signkey": sent.get("signkey"),
            "sent": sent,
        })
    for e in by_kind(events, "api.decrypt_resp"):
        if not isinstance(e.get("cipher"), str):
            continue
        resps.append({"encrypt_key": e.get("enk"), "ciphertext": e.get("cipher"), "plain": e.get("plain"), "status": e.get("status")})
    return reqs, resps


def build_http(events: list[dict]) -> list[dict]:
    responses = index_by(by_kind(events, "http.response"), "id")
    by_seq = {(e["_file"], e.get("seq")): e for e in events}
    decodes = {(e["_file"], e.get("response_id")): e for e in by_kind(events, "session.decode_aes") if e.get("response_id")}
    decrypts = {(e["_file"], e.get("cipher")): e for e in by_kind(events, "api.decrypt_resp") if isinstance(e.get("cipher"), str)}
    api_reqs = by_kind(events, "api.request")
    out = []
    for r in by_kind(events, "http.request"):
        f = r["_file"]
        resp = responses.get((f, r.get("id")), {})
        body = parse_json_text(resp.get("body_text"))
        rec: dict[str, Any] = {
            "method": r.get("method"), "host": r.get("host"), "path": r.get("path"),
            "query_keys": [p[0] for p in (r.get("query") or []) if isinstance(p, list)],
            "form_keys": [p[0] for p in ((r.get("body") or {}).get("form") or []) if isinstance(p, list)],
            "status": resp.get("status"), "duration_ms": resp.get("duration_ms"),
            "error_code": body.get("error_code") if isinstance(body, dict) else None,
            "cmd_id": None, "request_plain": None, "response_plain": None, "cipher": None,
        }
        for a in reversed(api_reqs):
            if a["_file"] != f or float(a.get("t") or 0) > float(r.get("t") or 0) + 1:
                continue
            target = a.get("url") or ""
            ep = a.get("endpoint") or {}
            a_path = urlsplit(target).path if target else ep.get("path")
            if a_path and a_path == r.get("path"):
                rec["cmd_id"] = a.get("cmd_id")
                break
        if r.get("plain_seq") is not None:
            enc = by_seq.get((f, r["plain_seq"]))
            if enc:
                rec["request_plain"] = parse_json_text(enc.get("plain"))
                rec["cipher"] = "session"
        if r.get("encrypt_param_seq") is not None:
            ep_ev = by_seq.get((f, r["encrypt_param_seq"]))
            if ep_ev:
                rec["request_plain"] = ep_ev.get("plain")
                rec["cipher"] = "param"
                rec["api_name"] = ep_ev.get("api_name")
        dec = decodes.get((f, resp.get("id")))
        if dec:
            rec["response_plain"] = parse_json_text(dec.get("plain"))
        elif isinstance(body, dict) and isinstance(body.get("data"), str) and (f, body["data"]) in decrypts:
            rec["response_plain"] = decrypts[(f, body["data"])].get("plain")
        elif isinstance(body, dict) and not isinstance(body.get("data"), str):
            rec["response_plain"] = body
        out.append(rec)
    return out


def build_login_flow(events: list[dict]) -> list[dict]:
    steps = []
    t0 = None
    responses = index_by(by_kind(events, "http.response"), "id")
    for e in events:
        k = e.get("kind")
        rec = None
        if k == "login.step":
            rec = {"source": e.get("source"), "step": e.get("step")}
            if e.get("path"):
                resp = responses.get((e["_file"], e.get("id")), {})
                body = parse_json_text(resp.get("body_text"))
                rec.update({"path": e.get("path"), "status": resp.get("status"),
                            "error_code": body.get("error_code") if isinstance(body, dict) else None})
        elif k == "di.call" and e.get("service") in LOGIN_SERVICES and e.get("service") != "key_sync":
            rec = {"source": "di:" + str(e.get("service")), "step": e.get("fn"), "ok": not e.get("error")}
        elif k == "worker.call":
            rec = {"source": "trust-worker", "step": e.get("method")}
        elif k == "api.encrypt_param":
            rec = {"source": "param-cipher", "step": e.get("api_name")}
        if rec is None:
            continue
        t = float(e.get("t") or 0)
        t0 = t if t0 is None else t0
        rec = {"t_ms": round(t - t0, 1), "ctx": e.get("ctx"), **rec}
        steps.append(rec)
    return steps


def build_wasm(events: list[dict], raw: bool) -> tuple[list[dict], list[dict]]:
    conv = b64_to_hex if raw else (lambda v: v)
    calls = []
    for e in by_kind(events, "wasm.call"):
        calls.append({
            "ctx": e.get("ctx"), "module": e.get("module"), "export": e.get("export"), "argv": e.get("argv"),
            "in": [{"arg": i.get("arg"), "len": i.get("len"), "bytes": conv(i.get("bytes"))} for i in e.get("in") or []],
            "ret": e.get("ret"), "retptr": conv(e.get("retptr")), "error": e.get("error"),
        })
    api = []
    pending: dict[tuple, dict] = {}
    for e in events:
        k = e.get("kind")
        if k == "di.call" and e.get("service") in WASM_SERVICES:
            api.append({"via": "di", "service": e.get("service"), "fn": e.get("fn"), "args": conv(e.get("args")),
                        "result": conv(e.get("result")), "error": e.get("error")})
        elif k == "worker.call":
            rec = {"via": "trust-worker", "service": "trust-protocol", "fn": e.get("method"), "args": conv(e.get("params")),
                   "result": None, "error": None}
            pending[(e["_file"], e.get("wid"), e.get("rpc_id"))] = rec
            api.append(rec)
        elif k == "worker.result":
            rec = pending.pop((e["_file"], e.get("wid"), e.get("rpc_id")), None)
            if rec is not None:
                rec["result"] = conv(e.get("result"))
                rec["error"] = e.get("error")
    return calls, api


# ---------------------------------------------------------------------- writer


def write_jsonl(path: Path, records: list[dict], mode: int) -> None:
    with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, mode), "w", encoding="utf-8") as fh:
        for r in records:
            fh.write(json.dumps(r, ensure_ascii=False, sort_keys=False) + "\n")
    os.chmod(path, mode)


def write_json(path: Path, value: Any, mode: int) -> None:
    with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, mode), "w", encoding="utf-8") as fh:
        json.dump(value, fh, ensure_ascii=False, indent=2)
        fh.write("\n")
    os.chmod(path, mode)


def convert(session_dir: Path, repo: Path, name: str | None = None, allow_secrets: bool = False,
            force: bool = False, dry_run: bool = False, proto_crate: str = "zalo-proto",
            client_crate: str = "zalo-client", max_per_file: int = 2000) -> dict:
    meta, events = load_session(session_dir)
    raw = meta["mode"] == "raw"
    if raw and not allow_secrets:
        raise CaptureError(
            "this is a RAW capture (session keys, cookies, message text). Re-run with --allow-secrets "
            "only for a throwaway account whose session you will log out before sharing the fixtures."
        )
    name = name or (session_dir.name if session_dir.name.endswith("-raw") or not raw else session_dir.name + "-raw")
    if not re.fullmatch(r"[A-Za-z0-9._-]+", name):
        raise CaptureError(f"bad fixture name: {name!r}")

    ws_headers, ws_frames = build_ws(events, raw)
    http = build_http(events)
    login = build_login_flow(events)
    wasm_calls, wasm_api = build_wasm(events, raw)
    proto_files: dict[str, list[dict]] = {"ws_headers.jsonl": ws_headers, "wasm_calls.jsonl": wasm_calls,
                                          "wasm_api_calls.jsonl": wasm_api}
    if raw:
        reqs, resps = build_param_cipher(events)
        proto_files.update({"ws_frames.jsonl": ws_frames, "session_cipher.jsonl": build_session_cipher(events),
                            "param_cipher.jsonl": reqs, "param_cipher_responses.jsonl": resps})
    client_files: dict[str, Any] = {"http_exchanges.jsonl": http}

    plan = {
        repo / "crates" / proto_crate / "tests" / "fixtures" / "captured" / name: proto_files,
        repo / "crates" / client_crate / "tests" / "fixtures" / "captured" / name: client_files,
    }
    file_mode = 0o600 if raw else 0o644
    summary: dict[str, Any] = {"mode": meta["mode"], "name": name, "events": len(events), "dirs": {}}
    for out_dir, files in plan.items():
        if not (repo / "crates" / out_dir.relative_to(repo).parts[1]).is_dir():
            raise CaptureError(f"crate not found: {out_dir.relative_to(repo).parts[1]} (is --repo right?)")
        counts = {f: min(len(r), max_per_file) for f, r in files.items()}
        summary["dirs"][str(out_dir.relative_to(repo))] = counts
        if dry_run:
            continue
        if out_dir.exists() and any(out_dir.iterdir()) and not force:
            raise CaptureError(f"{out_dir} exists and is not empty (use --force to overwrite)")
        out_dir.mkdir(parents=True, exist_ok=True)
        for fname, records in files.items():
            write_jsonl(out_dir / fname, records[:max_per_file], file_mode)
        if out_dir.name == name and "http_exchanges.jsonl" in files:
            write_json(out_dir / "login_flow.json", login, file_mode)
        write_json(out_dir / "manifest.json", {
            "schema": SCHEMA, "source_session": session_dir.name, "mode": meta["mode"],
            "contains_secrets": raw, "created": meta.get("created"), "files": counts,
        }, file_mode)
    summary["login_steps"] = len(login)
    return summary


# ------------------------------------------------------------------------ scan

SECRET_KEYS = {
    "zpw_enk", "zpw_sek", "zpw_kt", "enk", "encryptkey", "encrypt_key", "key", "dkey", "token", "refreshtoken",
    "refresh_token", "cookie", "privatekey", "private_key", "linkingsecretkey", "password", "imei", "zcid",
    "phone", "phone_number", "phonenumber", "phonenum", "message", "content", "msg", "display_name",
    "displayname", "zaloname", "cipher_key_b64", "key_b64", "encrypt_key",
    "viewer_key", "viewerkey", "zcid_ext", "public_ip",
}
# Key names that hold secrets by pattern (the policy in lib/redact.js): `viewer_key`
# leaked in the first real capture because only `viewerkey` was listed.
SECRET_KEY_RE = re.compile(r"(?:key|token)$|(?:^|_)ip$")
# Keys whose string values are never secret even though they match the pattern.
SECRET_KEY_EXEMPT = {"has_key", "key_type"}
AVATAR_KEY_RE = re.compile(r"avatar|^avt|_avt$")
URL_RE = re.compile(r"^(?:https?|wss?)://", re.I)
AVATAR_HOST_RE = re.compile(r"(?:^|[.-])ava(?:tar)?(?:[.-]|$)|avatar", re.I)
IPV4_RE = re.compile(r"(?<![\d./])(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?![\d.])")
IPV6_CAND_RE = re.compile(r"(?<![0-9A-Za-z:])(?:[0-9A-Fa-f]{0,4}:){2,7}[0-9A-Fa-f]{0,4}(?![0-9A-Za-z:])")
HOME_RE = re.compile(r"/(?:home|Users)/[^/\s\"'?#<>]+|\b[A-Za-z]:\\{1,2}Users\\{1,2}[^\\\s\"'<>]+")
# Alphanumeric boundaries: a digit run inside a hex string (an HMAC, a random
# GCM IV/AAD) is not a phone number. That false positive made the redact e2e test
# of tools/capture/web flaky (a random per-run HMAC matched now and then).
PHONE_RE = re.compile(r"(?<![0-9A-Za-z])(?:\+?84|0)\d{9,10}(?![0-9A-Za-z])")
B64_RE = re.compile(r"[A-Za-z0-9+/]{40,}={0,2}")
HEX_RE = re.compile(r"\b[0-9a-fA-F]{40,}\b")
SCAN_EXT = {".jsonl", ".json", ".txt"}

# Ids (web-1 leak audit, docs/re/capture-2026-12-06-web-1-ws.md §1): object keys
# shaped like uids / group ids / globalIds, and long digit runs under id-bearing
# keys. Mirrors ID_KEY_RES in lib/redact.js.
ID_KEY_RES = [
    re.compile(r"^-?\d{9,}(?:_\d+)?$"),
    re.compile(r"^[gG]\d{9,}$"),
    re.compile(r"^(?=[A-Z0-9]*\d)(?=[A-Z0-9]*[A-Z])[A-Z0-9]{16,}$"),
    re.compile(r"^[0-9a-fA-F]{24,}$"),
]
ID_VALUE_KEYS = {
    "uid", "uidfrom", "uid_from", "uidto", "uid_to", "userid", "user_id", "toid", "to_id", "idto", "id_to",
    "fromuid", "from_uid", "grid", "groupid", "group_id", "gid", "ownerid", "owner_id", "creatorid", "creator_id",
    "senderid", "sender_id", "receiverid", "receiver_id", "friendid", "friend_id", "memberids", "member_ids",
    "memverlist", "adminids", "admin_ids", "friend_pversion_map", "friend_ids", "globalmsgid", "send2me_id",
    "chatuid", "globaluids", "globalid", "conversations", "uids", "userids", "grids", "gids",
}
# `id` is a uid only inside these containers (path components, lower-cased).
ID_CONTEXT_RE = re.compile(r"(?:^|[.\]>])(?:profiles|changed_profiles|chatentries|data_list|items|members|gridinfomap)\b")
LONG_ID_RE = re.compile(r"^-?\d{15,20}$")
DIGITS_RE = re.compile(r"(?<![0-9A-Za-z])\d{9,}(?![0-9A-Za-z])")
BIRTHDAY_KEYS = {"sdob", "dob", "birthday", "birth_day", "dateofbirth", "date_of_birth"}
DEVICE_NAME_KEYS = {"devicename", "device_name"}
STATUS_ENUM_RE = re.compile(r"^(?:-?\d+|[a-z][a-z0-9_]{0,23})$")
# `$redacted` byte records: `hmac` and `head` are hex by construction.
BYTES_RECORD_HEX = {"hmac", "head"}
# Per URL path segment / query value. No "-": hyphenated slugs of public help
# pages and CDN font names are not blobs.
B64_SEG_RE = re.compile(r"[A-Za-z0-9+_]{40,}={0,2}")


def _is_id_key(k: str) -> bool:
    return 9 <= len(k) <= 64 and any(r.match(k) for r in ID_KEY_RES)


def _is_placeholder_leaf(v: Any) -> bool:
    return isinstance(v, str) and (PLACEHOLDER_RE.match(v) is not None or v.startswith("<redacted:"))


def _url_has_blob(leaf: str) -> bool:
    """Long base64/hex inside a URL, segment by segment: path separators do not
    glue public CDN paths into one "blob"."""
    parts = urlsplit(leaf)
    pieces = [p for p in parts.path.split("/") if p]
    pieces += [kv.split("=", 1)[-1] for kv in parts.query.split("&") if kv]
    for piece in pieces:
        piece = PLACEHOLDER_ANY_RE.sub("", piece)
        if B64_SEG_RE.search(piece) or HEX_RE.search(piece):
            return True
    return False


def _walk(v: Any, path: str):
    if isinstance(v, dict):
        for k, x in v.items():
            if "$redacted" in v and k in BYTES_RECORD_HEX:
                continue
            yield from _walk(x, f"{path}.{k}" if path else str(k))
    elif isinstance(v, list):
        for i, x in enumerate(v):
            yield from _walk(x, f"{path}[{i}]")
    else:
        yield path, v


def _has_ip(text: str) -> bool:
    """True for an IPv4/IPv6 address other than loopback or unspecified (a local test
    server on 127.0.0.1 is not personal)."""
    for m in IPV4_RE.finditer(text):
        ip = ipaddress.IPv4Address(m.group(0))
        if not (ip.is_loopback or ip.is_unspecified):
            return True
    for m in IPV6_CAND_RE.finditer(text):
        cand = m.group(0)
        if len(cand) < 3 or not re.search(r"[0-9A-Fa-f]", cand):
            continue
        try:
            ip6 = ipaddress.IPv6Address(cand)
        except ValueError:
            continue
        if not (ip6.is_loopback or ip6.is_unspecified):
            return True
    return False


def _unredacted_media_url(leaf: str) -> bool:
    """A URL whose path is not (at least partly) a placeholder."""
    if not URL_RE.match(leaf):
        return False
    parts = urlsplit(leaf)
    return bool(parts.path.strip("/")) and "<redacted:" not in parts.path


def _walk_keys(v: Any, path: str):
    """Every object key with its path, including keys of nested objects."""
    if isinstance(v, dict):
        for k, x in v.items():
            p = f"{path}.{k}" if path else str(k)
            yield p, str(k)
            yield from _walk_keys(x, p)
    elif isinstance(v, list):
        for i, x in enumerate(v):
            yield from _walk_keys(x, f"{path}[{i}]")


def _leaf_key(path: str, lower: bool = True) -> str:
    last = re.sub(r"(?:\[\d+\])+$", "", re.split(r"\.|<json>", path)[-1])
    return last.lower() if lower else last


def scan_value(v: Any, needles: list[str]) -> list[tuple[str, str]]:
    findings = []
    for path, key in _walk_keys(v, ""):
        if key.startswith("<redacted:"):
            continue
        if _is_id_key(key) or PHONE_RE.search(key):
            findings.append((path, "id-shaped object key"))
        for n in needles:
            if n and n in key:
                findings.append((path, f"key contains needle {n[:3]}..."))
    for path, leaf in _walk(v, ""):
        last = _leaf_key(path)
        id_map_entry = last.startswith("<redacted:id:") or _is_id_key(_leaf_key(path, lower=False))
        if isinstance(leaf, bool) or leaf is None:
            continue
        if isinstance(leaf, (int, float)):
            if last in BIRTHDAY_KEYS and leaf != 0:
                findings.append((path, "birthday"))
            elif (last in ID_VALUE_KEYS or (last == "id" and ID_CONTEXT_RE.search(path.lower()))
                  or (id_map_entry and LONG_ID_RE.match(str(leaf)))) and DIGITS_RE.search(str(leaf)):
                findings.append((path, "numeric id"))
            continue
        if not isinstance(leaf, str) or not leaf:
            continue
        stripped = PLACEHOLDER_ANY_RE.sub("", leaf)
        if not _is_placeholder_leaf(leaf):
            if last in BIRTHDAY_KEYS and leaf not in ("0", "null"):
                findings.append((path, "birthday"))
            if last in DEVICE_NAME_KEYS:
                findings.append((path, "device name"))
            if last == "status" and not STATUS_ENUM_RE.match(leaf):
                findings.append((path, "status text"))
        id_key = last in ID_VALUE_KEYS or last.endswith("uid") or last.endswith("uids") or (
            last == "id" and ID_CONTEXT_RE.search(path.lower()) is not None) or (
            # the value of an id-keyed map entry (globalId -> uid of /api/gid/decrypt)
            id_map_entry and LONG_ID_RE.match(stripped) is not None)
        if id_key and DIGITS_RE.search(stripped):
            findings.append((path, "numeric id"))
        for n in needles:
            if n and n in leaf:
                findings.append((path, f"contains needle {n[:3]}..."))
        secret_key = last in SECRET_KEYS or (SECRET_KEY_RE.search(last) is not None and last not in SECRET_KEY_EXEMPT)
        if secret_key and not PLACEHOLDER_RE.match(leaf) and leaf not in ("", "null"):
            findings.append((path, "unredacted value under a secret key"))
        if leaf[:1] in "{[":
            inner = parse_json_text(leaf)
            if isinstance(inner, (dict, list)):
                # JSON in a string: judged value by value (a URL list is not one
                # long blob; the 212 KB sticker catalogue of web-1 was).
                findings.extend((f"{path}<json>{p}", why) for p, why in scan_value(inner, needles))
                continue
        if _has_ip(stripped):
            findings.append((path, "IP address"))
        if (AVATAR_KEY_RE.search(last) or ("profile" in path.lower() and URL_RE.match(leaf))
                or (URL_RE.match(leaf) and AVATAR_HOST_RE.search(urlsplit(leaf).netloc))) and _unredacted_media_url(leaf):
            findings.append((path, "avatar / profile image URL"))
        if HOME_RE.search(stripped):
            findings.append((path, "home directory path (OS user name)"))
        if PHONE_RE.search(stripped):
            findings.append((path, "phone-number-like string"))
        if (_url_has_blob(leaf) if URL_RE.match(leaf) else (B64_RE.search(stripped) or HEX_RE.search(stripped))):
            findings.append((path, "long base64/hex blob"))
    return findings


def scan_paths(paths: list[Path], needles: list[str]) -> list[str]:
    report = []
    files: list[Path] = []
    for p in paths:
        files.extend(sorted(x for x in p.rglob("*") if x.suffix in SCAN_EXT) if p.is_dir() else [p])
    for f in files:
        text = f.read_text("utf-8", errors="replace")
        docs = [(i, l) for i, l in enumerate(text.splitlines(), 1) if l.strip()] if f.suffix == ".jsonl" else [(1, text)]
        for lineno, doc in docs:
            try:
                value = json.loads(doc)
            except json.JSONDecodeError:
                value = doc
            for path, why in scan_value(value, needles):
                report.append(f"{f}:{lineno}: {path}: {why}")
    return report
