'use strict';

// Redaction for zalor capture events.
//
// Runs in the Electron preload (Node), before anything touches the disk. In
// redact mode every value that can identify the account or unlock the session is
// replaced by a stable placeholder `<redacted:CATEGORY[:len=N]:HMAC12>`, where
// HMAC12 is the first 12 hex digits of HMAC-SHA256(salt, value). The salt is
// random per capture session, so equal values stay equal inside one capture and
// cannot be correlated across captures. The shape of objects, arrays, URLs and
// JSON-in-string payloads is kept.
//
// The policy is deliberately greedy: unknown long base64/hex blobs, phone-like
// and e-mail-like strings, and every query value outside a short allowlist are
// redacted too. Over-redaction costs a test vector; under-redaction leaks a
// session.

const crypto = require('crypto');

const SCHEMA = 1;

// Lower-cased object keys and the category their values fall into.
const KEY_RULES = new Map();
function rule(category, keys) {
  for (const key of keys) KEY_RULES.set(key, category);
}

rule('secret', [
  'zpw_enk', 'zpw_sek', 'zpw_kt', 'enk', 'encryptkey', 'encrypt_key', 'secretkey',
  'secret_key', 'secret', 'cipherkey', 'cipher_key', 'key', 'keydata', 'key_data', 'dkey',
  'token', 'tokenid', 'token_id', 'ntk', 'refreshtoken', 'refresh_token', 'access_token',
  'accesstoken', 'session_key', 'sessionkey', 'sessionrecord', 'session_record', 'ssk',
  'privatekey', 'private_key', 'privkey', 'linkingsecretkey', 'linking_secret_key',
  'password', 'passwd', 'cookie', 'set-cookie', 'zcid', 'signkey', 'cptch_cert',
  'captcha_cert', 'quest_cert', 'base64_qr', 'qrcode', 'qr_code', 'enc_link_data',
  'enc_link_hmac', 'enclinkingmetadata', 'encaccountsign', 'encdevicesign', 'encpk',
  'accountsignature', 'devicesignature', 'signature', 'linkingmetadata',
  'authorization', 'x-za-auth', 'imei', 'z_uuid', 'viewerkey', 'viewer_key',
  // ParamCipher key-derivation input; low risk alone, but it is per-install.
  'zcid_ext'
]);
rule('ip', ['ip', 'public_ip', 'publicip', 'local_ip', 'localip', 'client_ip', 'clientip', 'ip_address', 'ipaddress', 'remote_ip', 'remoteip']);
rule('phone', ['phone', 'phone_number', 'phonenumber', 'phonenum', 'phone_num', 'mobile', 'msisdn']);
rule('id', [
  'uid', 'uidfrom', 'uid_from', 'uidto', 'uid_to', 'userid', 'user_id', 'toid', 'to_id',
  'idto', 'id_to', 'fromuid', 'from_uid', 'grid', 'groupid', 'group_id', 'ownerid',
  'owner_id', 'creatorid', 'creator_id', 'master_id', 'masterid', 'companionid',
  'companion_id', 'linkid', 'link_id', 'logged_uids', 'memberids', 'member_ids',
  'friendid', 'friend_id', 'senderid', 'sender_id', 'receiverid', 'receiver_id',
  'computer_name', 'computername', 'hostname', 'email', 'mail', 'username', 'user_name',
  'globalid', 'primarypublicidentitykey', 'publicidentitykey', 'publickey', 'public_key',
  'identitykey', 'identity_key', 'receiveridentity', 'senderidentity', 'relinkid',
  // Id lists and fields found by the web-1 leak audit (capture-2026-12-06-web-1-ws.md §1).
  'memverlist', 'adminids', 'admin_ids', 'friend_pversion_map', 'friend_ids', 'friendids',
  'globalmsgid', 'global_msg_id', 'send2me_id', 'send2meid', 'chatuid', 'chat_uid',
  'globaluids', 'globaluid', 'global_uids', 'gid', 'gids', 'uids', 'userids', 'user_ids',
  'grids', 'groupids', 'group_ids'
]);
rule('name', [
  'display_name', 'displayname', 'zaloname', 'zalo_name', 'dname', 'fromd', 'name',
  'fullname', 'full_name', 'nickname', 'alias', 'devicename', 'device_name'
]);
// Birthdays: `sdob` (string) and `dob` (number) of profiles.
rule('dob', ['dob', 'sdob', 'birthday', 'birth_day', 'dateofbirth', 'date_of_birth']);
rule('text', [
  'message', 'msg', 'content', 'text', 'title', 'desc', 'description', 'caption',
  'plaintext', 'question', 'answer', 'note', 'status_msg', 'statusmsg', 'bio', 'quote'
]);
// Ciphertext fields. They share the `blob` label with unknown base64/hex blobs so
// that equal ciphertexts get equal placeholders wherever they appear.
rule('ct', ['cipher', 'ciphertext', 'encrypted_data', 'encrypted_params', 'params']);
// Payload text fields: parsed and walked by key when they hold JSON, otherwise
// replaced whole.
rule('opaque', ['plain', 'payload_text', 'decoded_text', 'body_text', 'response_text']);
rule('media', [
  'avatar', 'avt', 'thumb', 'thumburl', 'thumb_url', 'normalurl', 'hdurl', 'href',
  'cover', 'fileurl', 'file_url', 'oriurl', 'src', 'link'
]);

// Key-name patterns, tried (in order) when a key has no exact rule above.
// `viewer_key` leaked in the first real capture because only `viewerkey` was
// listed, so every `*key` / `*token` name is now a secret by default.
const KEY_PATTERNS = [
  [/(?:^|_)ip$|^ip_|_ip_|ipaddr|ip_address/, 'ip'],
  [/avatar|^avt|_avt$/, 'media'],
  [/key$|token$/, 'secret']
];

// Category of an object key: exact rule first, then the patterns.
function categoryForKey(key) {
  const lk = String(key).toLowerCase();
  const exact = KEY_RULES.get(lk);
  if (exact) return exact;
  for (const [re, category] of KEY_PATTERNS) if (re.test(lk)) return category;
  return undefined;
}

// Query/form parameters that are protocol constants, kept verbatim.
const QUERY_ALLOW = new Set([
  'zpw_ver', 'zpw_type', 'type', 'client_version', 'enc_ver', 'lang', 'language', 't',
  'ts', 'os', 'sp_mtn', 'bkt', 'theme_index', 'size', 'avatar_size', 'nretry'
]);
// Query/form parameters that carry ciphertext.
const QUERY_CIPHER = new Set(['params', 'data']);

// Event envelope fields that are metadata and never secret.
const ENVELOPE_KEEP = new Set([
  'v', 't', 'seq', 'ctx', 'pid', 'kind', 'id', 'sock', 'wid', 'rpc_id', 'method', 'status',
  'status_text', 'duration_ms', 'ms', 'api_name', 'cmd_id', 'sub_cmd_id', 'header', 'export',
  'module', 'service', 'fn', 'step', 'source', 'dir', 'encrypt', 'codec', 'mode', 'page',
  'schema', 'host', 'origin', 'error_code', 'response_type', 'content_type', 'truncated',
  'len', 'plain_seq', 'response_id', 'encrypt_param_seq', 'arg', 'ptr',
  'tag_length', 'mime', 'resource_type', 'via', 'opcode', 'alg', 'format', 'ok', 'where', 'session', 'ua', 'versions', 'version',
  'capture_version', 'frame', 'readyState', 'url_kind', 'attempts', 'has_key', 'key_len',
  'key_bytes', 'phase', 'stage', 'call', 'reason', 'protocol', 'has_new'
]);

// Objects below a key matching this hold one account's profile: URLs are
// treated as media and timestamps are redacted.
const PROFILE_KEY_RE = /profile/;
const TIME_KEY_RE = /time|date|^ts$|_ts$|^ts_|dob|birth|created|updated|last_?action|since|expire/;
const IDENT_RE = /^[A-Za-z_$][\w$]{0,127}$/;

// Object keys that are ids (uid/group-id/globalId maps such as `profiles`,
// `changed_profiles`, `gridInfoMap`, `gridVerMap`, `/api/gid/decrypt`
// `data.data`): 9+ digit numbers (optionally `_<version>`, optionally `g`
// prefixed), uppercase alphanumeric globalIds of 16+ characters, long hex. They
// get the same placeholder as the equal value would, so links survive.
const ID_KEY_RES = [
  /^-?\d{9,}(?:_\d+)?$/,
  /^[gG]\d{9,}$/,
  /^(?=[A-Z0-9]*\d)(?=[A-Z0-9]*[A-Z])[A-Z0-9]{16,}$/,
  /^[0-9a-f]{24,}$/i
];
function isIdKey(key) {
  const k = String(key);
  if (k.length < 9 || k.length > 64) return false;
  for (const re of ID_KEY_RES) if (re.test(k)) return true;
  return PHONE_RE.test(k) || EMAIL_RE.test(k);
}
// `<uid>_<version>` strings (memVerList, friend_pversion_map): the uid part is
// redacted with the plain uid's placeholder, the version is kept.
const UID_VER_RE = /^(\d{9,})_(\d{1,12})$/;
// A uid-sized number (not a 13-digit ms timestamp or version).
const LONG_ID_VALUE_RE = /^-?\d{15,20}$/;
// Arrays whose object elements carry a uid in `id` (chatEntries, data_list,
// items of the conversation/profile APIs).
const ID_CONTAINER_KEYS = new Set(['chatentries', 'data_list', 'datalist', 'items', 'members', 'memberlist', 'currentmems', 'updatemems']);
// Arrays of plain ids under a generic name (labelData[].conversations[]). Only
// primitive elements are redacted; objects are walked normally.
const ID_LIST_KEYS = new Set(['conversations']);
// Protocol enums kept verbatim even below a text key (cmd 601/603 controls).
const ENUM_KEYS = new Set(['act', 'act_type', 'acttype']);
const ENUM_VALUE_RE = /^[A-Za-z0-9_.:-]{1,64}$/;
// Keys whose presence marks an object as one person's profile.
const PROFILE_HINT_KEYS = ['displayName', 'zaloName', 'display_name', 'zalo_name', 'avatar', 'sdob', 'dob', 'userId', 'username', 'phoneNumber'];
// A `status` that is a protocol enum, not profile status text.
const STATUS_ENUM_RE = /^(?:-?\d+|[a-z][a-z0-9_]{0,23})$/;
// data: URIs (the QR login image encodes the login token): the payload after
// the comma becomes a blob placeholder.
const DATA_URI_RE = /^(data:[^,]{0,100},)([\s\S]{24,})$/;
// Event kinds whose byte records are key material or wasm buffers: no `head`.
const NO_HEAD_KIND_RE = /^(?:webcrypto\.import_key|wasm\.|di\.call|worker\.)/;
// Hosts that serve profile images; every path segment of their URLs is hashed.
const AVATAR_HOST_RE = /(?:^|[.-])ava(?:tar)?(?:[.-]|$)|avatar/i;

const PHONE_RE = /^\+?(?:84|0)\d{8,10}$/;
const EMAIL_RE = /^[^\s@]{1,64}@[^\s@]{1,255}\.[a-z]{2,}$/i;
const BASE64ISH_RE = /^[A-Za-z0-9+/_-]{24,}={0,2}$/;
const URLENC_B64_RE = /^(?:[A-Za-z0-9_-]|%2[BbFf]|%3[Dd]|\+|\/){24,}$/;
const HEX_RE = /^[0-9a-fA-F]{32,}$/;
const URL_RE = /^(?:https?|wss?):\/\//i;
const IPV4_RE = /^(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)$/;
const IPV4_IN_TEXT_RE = /(?<![\d./])(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?![\d.])/g;
// Home directories of any user, for paths that do not start with this
// machine's home (another account, a copied capture).
const ANY_HOME_RE = /\/(?:home|Users)\/[^/\s"'?#<>]+|\b[A-Za-z]:\\Users\\[^\\\s"'<>]+/g;

let net = null;
try { net = require('net'); } catch (_) { /* not in Node */ }

function isIp(s) {
  if (typeof s !== 'string' || s.length < 2 || s.length > 64) return false;
  if (IPV4_RE.test(s)) return true;
  if (s.indexOf(':') < 0 || !/^[0-9A-Fa-f:.%a-z]+$/.test(s)) return false;
  if (net && typeof net.isIPv6 === 'function') return net.isIPv6(s);
  return /^[0-9A-Fa-f:]+$/.test(s) && (s.includes('::') || s.split(':').length === 8);
}

function escapeRe(s) {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function defaultHome() {
  try { return require('os').homedir(); } catch (_) { return null; }
}
const HEAD_BYTES = 2;

function isPlainObject(v) {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

// Quote integer literals of 16+ digits outside strings so JSON.parse keeps them
// exact (they come back as strings). Zalo ids are 64-bit.
function quoteBigInts(text) {
  let out = '';
  let i = 0;
  const n = text.length;
  while (i < n) {
    const c = text[i];
    if (c === '"') {
      let j = i + 1;
      while (j < n && text[j] !== '"') j += text[j] === '\\' ? 2 : 1;
      out += text.slice(i, j + 1);
      i = j + 1;
    } else if (c === '-' || (c >= '0' && c <= '9')) {
      let j = i + 1;
      while (j < n && /[0-9eE.+-]/.test(text[j])) j++;
      const token = text.slice(i, j);
      out += /^-?\d{16,}$/.test(token) ? '"' + token + '"' : token;
      i = j;
    } else {
      out += c;
      i++;
    }
  }
  return out;
}

function parseJsonLossless(text) {
  if (typeof text !== 'string') return undefined;
  const s = text.trim();
  if (!(s.startsWith('{') && s.endsWith('}')) && !(s.startsWith('[') && s.endsWith(']'))) return undefined;
  try { return JSON.parse(quoteBigInts(s)); } catch (_) { return undefined; }
}

function createRedactor({ salt, mode = 'redact', scrub = [], home } = {}) {
  if (mode !== 'redact' && mode !== 'raw') throw new Error('mode must be redact or raw');
  if (mode === 'redact' && (!salt || salt.length < 16)) throw new Error('redact mode needs a salt of at least 16 bytes');

  // Values learned from secret/phone/id/name fields; any later string that
  // contains one of them gets that substring replaced, wherever it appears.
  const learned = new Map();
  for (const value of scrub) {
    if (typeof value === 'string' && value.length >= 4) learned.set(value, 'scrub');
  }

  // The local home directory is replaced by `~` everywhere (file:// URLs of
  // the app, stack traces): it holds the OS user name.
  let homeDir = home === undefined ? defaultHome() : home;
  if (typeof homeDir === 'string') homeDir = homeDir.replace(/[\\/]+$/, '');
  const homeRe = typeof homeDir === 'string' && homeDir.length >= 2
    ? new RegExp(escapeRe(homeDir) + '(?=[\\\\/]|$|[^A-Za-z0-9_.-])', 'g')
    : null;

  function stripHome(s) {
    if (s.indexOf('/') < 0 && s.indexOf('\\') < 0) return s;
    let out = homeRe ? s.replace(homeRe, '~') : s;
    if (out.indexOf('/home/') >= 0 || out.indexOf('/Users/') >= 0 || out.indexOf(':\\Users\\') >= 0) out = out.replace(ANY_HOME_RE, '~');
    return out;
  }

  function hmac(value) {
    return crypto.createHmac('sha256', salt).update(String(value), 'utf8').digest('hex').slice(0, 12);
  }

  function placeholder(category, value, withLen) {
    const s = String(value);
    return withLen
      ? `<redacted:${category}:len=${s.length}:${hmac(s)}>`
      : `<redacted:${category}:${hmac(s)}>`;
  }

  function learn(value, category) {
    const s = String(value);
    if (s.length >= 6 && !s.startsWith('<redacted:') && learned.size < 5000) learned.set(s, category);
  }

  function scrubString(s) {
    if (s.length < 4) return s;
    let out = stripHome(s);
    if (!learned.size) return out;
    for (const [value, category] of learned) {
      if (out.includes(value)) out = out.split(value).join(placeholder(category, value, false));
    }
    return out;
  }

  // Bytes of the event being redacted: 0 for key material and wasm buffers
  // (NO_HEAD_KIND_RE), where even 2 bytes would be 16 bits of a key.
  let eventHead = HEAD_BYTES;

  // `{len, head, hmac}` for a `{$b64}` record. `head` is left out when 0.
  function redactBytes(obj, head = eventHead) {
    const b64 = obj.$b64;
    const buf = Buffer.from(String(b64), 'base64');
    const out = {
      $redacted: 'bytes',
      len: typeof obj.len === 'number' ? obj.len : buf.length
    };
    if (head > 0) out.head = buf.subarray(0, head).toString('hex');
    out.hmac = hmac('bytes:' + b64);
    return out;
  }

  function redactId(s) {
    const m = UID_VER_RE.exec(s);
    if (m) { learn(m[1], 'id'); return placeholder('id', m[1], false) + '_' + m[2]; }
    learn(s, 'id');
    return placeholder('id', s, false);
  }

  function redactDataUri(s) {
    const m = DATA_URI_RE.exec(s);
    return m ? m[1] + placeholder('blob', m[2], true) : null;
  }

  // Long path segments with a digit (ids, hashes) are hashed. A trailing file
  // extension does not protect a segment (`<32 hex>.jpg` avatar file names).
  function redactPathSegment(seg) {
    const dot = seg.lastIndexOf('.');
    const base = dot > 0 && seg.length - dot <= 6 ? seg.slice(0, dot) : seg;
    if (base.length >= 16 && /^[A-Za-z0-9_%=-]+$/.test(base) && (/\d/.test(base) || /^[0-9a-fA-F]{32,}$/.test(base))) {
      return placeholder('path', seg, false);
    }
    return scrubString(seg);
  }

  function redactUrl(url) {
    let u;
    try { u = new URL(url); } catch (_) { return placeholder('url', url, true); }
    // Avatar CDN paths identify the account in every segment, not only the
    // file name: same treatment as a media field (and the same placeholder).
    if (u.protocol !== 'file:' && AVATAR_HOST_RE.test(u.hostname)) return redactMediaUrl(url);
    let path;
    if (u.protocol === 'file:') {
      // Local app files: only the home directory (the OS user name) is personal.
      let p = u.pathname;
      try { p = decodeURIComponent(p); } catch (_) { /* keep encoded */ }
      path = scrubString(p);
      if (path.startsWith('/~')) path = path.slice(1);
    } else {
      path = u.pathname.split('/').map(redactPathSegment).join('/');
    }
    const query = redactQueryPairs(splitQuery(u.search.slice(1)));
    const qs = query.map(([k, v]) => (v === null ? k : `${k}=${v}`)).join('&');
    return `${u.protocol}//${u.host}${path}${qs ? '?' + qs : ''}`;
  }

  // Media (avatars, covers, attachments): keep scheme and host, hash the whole
  // path, drop the query. The path of a profile image identifies the account.
  function redactMediaUrl(url) {
    let u;
    try { u = new URL(url); } catch (_) { return placeholder('media', url, true); }
    const p = u.pathname;
    return `${u.protocol}//${u.host}/${p && p !== '/' ? placeholder('media', p + u.search, false) : ''}`;
  }

  function redactQueryValue(key, value) {
    const k = String(key).toLowerCase();
    if (value === null || value === undefined) return value;
    if (QUERY_ALLOW.has(k)) return scrubString(String(value));
    if (QUERY_CIPHER.has(k)) return placeholder('blob', value, true);
    const category = categoryForKey(k);
    if (category === 'secret' || category === 'phone' || category === 'id' || category === 'name' || category === 'ip') learn(value, category);
    return placeholder(category || 'query', value, category === 'text' || !category);
  }

  function redactQueryPairs(pairs) {
    return pairs.map(([k, v]) => [k, redactQueryValue(k, v)]);
  }

  function redactString(s, category) {
    if (category === 'opaque') {
      const parsed = parseJsonLossless(s);
      if (parsed !== undefined) return JSON.stringify(walk(parsed, null));
      return s.length ? placeholder('opaque', s, true) : s;
    }
    if (category === 'ct') return s.length ? placeholder('blob', s, true) : s;
    if (category) {
      const parsed = parseJsonLossless(s);
      if (parsed !== undefined) return JSON.stringify(walk(parsed, category));
      if (category === 'id') return redactId(s);
      if (category !== 'text' && category !== 'media') learn(s, category);
      if (category === 'media' && URL_RE.test(s)) return redactMediaUrl(s);
      if (category === 'media' && s.startsWith('data:')) { const d = redactDataUri(s); if (d) return d; }
      return placeholder(category, s, category === 'text');
    }
    const parsed = parseJsonLossless(s);
    if (parsed !== undefined) return JSON.stringify(walk(parsed, null));
    if (URL_RE.test(s)) return redactUrl(s);
    if (s.startsWith('data:')) { const d = redactDataUri(s); if (d) return d; }
    if (isIp(s)) { learn(s, 'ip'); return placeholder('ip', s, false); }
    if (PHONE_RE.test(s)) { learn(s, 'phone'); return placeholder('phone', s, false); }
    if (EMAIL_RE.test(s)) { learn(s, 'id'); return placeholder('id', s, false); }
    if (HEX_RE.test(s) || BASE64ISH_RE.test(s) || (s.length >= 24 && URLENC_B64_RE.test(s) && /%2[BbFf]|%3[Dd]/.test(s))) {
      return placeholder('blob', s, true);
    }
    const out = scrubString(s);
    return out.indexOf('.') >= 0 ? out.replace(IPV4_IN_TEXT_RE, (ip) => { learn(ip, 'ip'); return placeholder('ip', ip, false); }) : out;
  }

  // Scope flags: `profile` (below a *profile* key; inherited by the whole
  // subtree) and `idObj` (this object's own `id` key is a uid; not inherited).
  const PROFILE_SCOPE = Object.freeze({ profile: true });
  const ID_SCOPE = Object.freeze({ idObj: true });
  const PROFILE_ID_SCOPE = Object.freeze({ profile: true, idObj: true });

  function childScope(scope, lk, idObj) {
    const profile = !!(scope && scope.profile) || PROFILE_KEY_RE.test(lk);
    if (idObj) return profile ? PROFILE_ID_SCOPE : ID_SCOPE;
    return profile ? PROFILE_SCOPE : null;
  }

  function looksLikeProfile(obj) {
    for (const k of PROFILE_HINT_KEYS) if (Object.prototype.hasOwnProperty.call(obj, k)) return true;
    return false;
  }

  // Leaf rules that depend on the key and the surrounding object, tried before
  // the generic walk. Returns undefined when no rule applies.
  function redactContextLeaf(lk, v, category, scope, parent) {
    if (ENUM_KEYS.has(lk) && typeof v === 'string' && ENUM_VALUE_RE.test(v)) return v;
    if (lk === 'status' && typeof v === 'string' && v && !v.startsWith('<redacted:')) {
      // Profile status text (free text; one held a phone number). Short
      // lower-case words and numbers outside a profile are protocol enums.
      if ((scope && scope.profile) || looksLikeProfile(parent) || !STATUS_ENUM_RE.test(v)) return placeholder('text', v, true);
      return undefined;
    }
    if (lk === 'id' && scope && scope.idObj && (typeof v === 'string' || typeof v === 'number') && String(v).length >= 6) {
      return redactId(String(v));
    }
    // The QR session code of /account/authen/qr/generate ("<n>.<n>.<ms>.<hex>").
    if (lk === 'code' && typeof v === 'string' && v.length >= 24) return placeholder('secret', v, false);
    if (ID_LIST_KEYS.has(lk) && Array.isArray(v) && !category) {
      return v.map((x) => (x !== null && typeof x === 'object' ? walk(x, null, childScope(scope, lk)) : walk(x, 'id', null)));
    }
    if (ID_LIST_KEYS.has(lk) && typeof v === 'string' && !category) {
      const parsed = parseJsonLossless(v);
      if (Array.isArray(parsed)) return JSON.stringify(redactContextLeaf(lk, parsed, category, scope, parent));
    }
    return undefined;
  }

  // Leaf rules that only apply inside a profile object. Returns undefined when
  // no rule applies.
  function redactProfileLeaf(lk, v, category) {
    if (TIME_KEY_RE.test(lk) && (typeof v === 'number' || (typeof v === 'string' && /^\d{9,14}$/.test(v)))) {
      return placeholder('time', v, false);
    }
    if (typeof v === 'string' && URL_RE.test(v) && (!category || category === 'media')) return redactMediaUrl(v);
    return undefined;
  }

  // `inherited` is the category of the nearest sensitive ancestor key: every
  // leaf string below it is redacted with that category. `scope` carries
  // context flags (`profile`) down the tree.
  function walk(value, inherited, scope) {
    if (value === null || value === undefined) return value;
    if (typeof value === 'string') return redactString(value, inherited);
    if (inherited === 'opaque' || inherited === 'ct') {
      if (isPlainObject(value) && typeof value.$b64 === 'string') return redactBytes(value);
      inherited = inherited === 'ct' ? 'ct' : null;
    }
    if (typeof value === 'number' || typeof value === 'bigint') {
      if (inherited && inherited !== 'text' && inherited !== 'media' && inherited !== 'ct') {
        learn(value, inherited);
        return placeholder(inherited, value, false);
      }
      return value;
    }
    if (typeof value === 'boolean') return value;
    if (Array.isArray(value)) return value.map((v) => walk(v, inherited, scope));
    if (isPlainObject(value)) {
      if (typeof value.$b64 === 'string') return redactBytes(value, inherited === 'secret' ? 0 : eventHead);
      if (value.$bigint !== undefined) return walk(String(value.$bigint), inherited, scope);
      const out = {};
      // An id-keyed map (uid -> profile, globalId -> uid): its long numeric
      // values are ids too, whatever their key (`/api/gid/decrypt` also has a
      // "-1" entry).
      let idMap = false;
      for (const key in value) if (isIdKey(key)) { idMap = true; break; }
      for (const [rawKey, v] of Object.entries(value)) {
        // Ids used as object keys get the placeholder of the equal value.
        const idKey = isIdKey(rawKey);
        const k = idKey ? redactId(rawKey) : rawKey;
        const lk = k.toLowerCase();
        if (idMap && (typeof v === 'string' || typeof v === 'number') && LONG_ID_VALUE_RE.test(String(v))) {
          out[k] = redactId(String(v));
          continue;
        }
        if (idKey) {
          out[k] = walk(v, inherited, childScope(scope, '', true));
          continue;
        }
        if ((lk === 'query' || lk === 'form') && Array.isArray(v) && v.every(Array.isArray)) {
          out[k] = redactQueryPairs(v);
          continue;
        }
        if ((lk === 'url' || lk === 'response_url') && typeof v === 'string' && !inherited) {
          out[k] = redactUrl(v);
          continue;
        }
        const category = categoryForKey(lk) || inherited;
        const ctxLeaf = redactContextLeaf(lk, v, categoryForKey(lk), scope, value);
        if (ctxLeaf !== undefined) { out[k] = ctxLeaf; continue; }
        if (scope && scope.profile) {
          const leaf = redactProfileLeaf(lk, v, category);
          if (leaf !== undefined) { out[k] = leaf; continue; }
        }
        out[k] = walk(v, category, childScope(scope, lk, ID_CONTAINER_KEYS.has(lk) && Array.isArray(v)));
      }
      return out;
    }
    return value;
  }

  // Fields of a capture event that need special handling; everything else
  // outside ENVELOPE_KEEP is walked generically.
  function redactEvent(event) {
    if (mode === 'raw') return event;
    if (!isPlainObject(event)) return walk(event, null);
    const saved = eventHead;
    eventHead = typeof event.kind === 'string' && NO_HEAD_KIND_RE.test(event.kind) ? 0 : HEAD_BYTES;
    try {
      return redactEventFields(event);
    } finally {
      eventHead = saved;
    }
  }

  function redactEventFields(event) {
    const out = {};
    for (const [k, v] of Object.entries(event)) {
      if (k === 'methods' && event.kind === 'hook.installed' && Array.isArray(v)) {
        // Method names of a hooked service: identifiers, not secrets.
        out[k] = v.map((m) => (typeof m === 'string' && IDENT_RE.test(m) ? scrubString(m) : walk(m, null)));
      } else if (k === 'url' || k === 'response_url' || k === 'href') {
        out[k] = typeof v === 'string' ? redactUrl(v) : walk(v, null);
      } else if (k === 'path') {
        out[k] = typeof v === 'string' ? redactUrl('https://x' + (v.startsWith('/') ? v : '/' + v)).slice('https://x'.length) : v;
      } else if (k === 'query' || k === 'form') {
        out[k] = Array.isArray(v) ? redactQueryPairs(v.filter(Array.isArray)) : walk(v, null);
      } else if (k === 'raw' && isPlainObject(v) && typeof v.$b64 === 'string') {
        // Websocket frames: keep the 4-byte header visible.
        out[k] = redactBytes(v, 4);
      } else if (k === 'body_bin' && isPlainObject(v) && typeof v.$b64 === 'string') {
        // Binary response bodies (Sync V2 batch files): size and hash only.
        out[k] = redactBytes(v, 0);
      } else if (k === 'headers' && isPlainObject(v)) {
        const h = {};
        for (const [hk, hv] of Object.entries(v)) {
          const lk = hk.toLowerCase();
          h[hk] = lk === 'content-type' || lk === 'x-za-requestid' || lk === 'accept' ? hv : placeholder('header', hv, false);
        }
        out[k] = h;
      } else if (ENVELOPE_KEEP.has(k)) {
        out[k] = typeof v === 'string' ? scrubString(v) : v;
      } else {
        const lk = k.toLowerCase();
        out[k] = walk(v, categoryForKey(lk) || null, childScope(null, lk));
      }
    }
    return out;
  }

  return { mode, redactEvent, walk, redactUrl, redactMediaUrl, placeholder, hmac, learned, stripHome, redactBytes, isIdKey };
}

function splitQuery(qs) {
  if (!qs) return [];
  return qs.split('&').filter(Boolean).map((part) => {
    const eq = part.indexOf('=');
    const rawKey = eq < 0 ? part : part.slice(0, eq);
    const rawVal = eq < 0 ? null : part.slice(eq + 1);
    const dec = (s) => { try { return decodeURIComponent(s); } catch (_) { return s; } };
    return [dec(rawKey), rawVal === null ? null : dec(rawVal)];
  });
}

module.exports = {
  SCHEMA, createRedactor, splitQuery, quoteBigInts, parseJsonLossless, KEY_RULES, QUERY_ALLOW,
  KEY_PATTERNS, categoryForKey, isIp, isIdKey, ID_KEY_RES, NO_HEAD_KIND_RE
};
