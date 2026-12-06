/**
 * patch-zalor-capture.js
 *
 * Optional, development-only patch for zalo-for-linux that installs the zalor
 * traffic capture (tools/capture in the zalor repo). It is NOT part of the
 * normal zalo-for-linux build and must never ship in a release.
 *
 * Why a patch and not a userscript: the Userscripts plugin only injects into
 * pc-dist/index.html and child.html, at `dom-ready` (after the webpack bundles
 * have run), in the main world where there is no file-system access. The QR
 * login runs in login.html, the websocket and libzproto run in the hidden
 * shared-worker.html window, the trust wasm runs in a Web Worker, and the capture
 * must write 0600 files and read ZALOR_CAPTURE from the environment. All of
 * that needs the preload and the HTML entry points.
 *
 * What it changes under app/ (all edits are marked and reversible):
 *   1. copies hooks/zalor-capture.js to pc-dist/zalor-capture.js;
 *   2. inserts <script src="zalor-capture.js"> as the first script of
 *      login.html, index.html, child.html, shared-worker.html, compact-app.html;
 *   3. appends the capture sink (lib/sink-preload.js + lib/redact.js) to
 *      main-dist/preload-render.js, preload-shared-worker.js and
 *      compact-app-preload.js;
 *   4. prepends a guarded importScripts("zalor-capture.js") to
 *      pc-dist/trust-worker.*.js.
 *
 * Everything stays inert unless ZALOR_CAPTURE is set (or the flag file exists):
 * the sink is only exposed when enabled, and the page hooks return immediately
 * without it.
 *
 * Usage (run after `npm run apply-patches`, so the other patches see pristine
 * bundles):
 *   node patch-zalor-capture.js [APP_DIR]            apply (idempotent)
 *   node patch-zalor-capture.js --revert [APP_DIR]   remove every edit
 *   node patch-zalor-capture.js --status [APP_DIR]   report what is applied
 * APP_DIR defaults to $ZALO_APP_DIR, then ../utils/paths APP_DIR when this file
 * sits in zalo-for-linux/scripts/patches/, then ~/Projects/zalo-for-linux/app.
 * Sources are read from $ZALOR_CAPTURE_SRC or the directory of this file.
 */

'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');

let logger;
try {
  logger = require('../utils/logger');
} catch (_) {
  logger = {
    info: (...a) => console.log('  i', ...a),
    success: (...a) => console.log('  ok', ...a),
    warn: (...a) => console.warn('  !', ...a),
    error: (...a) => console.error('  x', ...a),
    dim: (...a) => console.log('   ', ...a),
  };
}

const BEGIN = 'zalor-capture:begin';
const END = 'zalor-capture:end';
const HOOK_FILE = 'zalor-capture.js';
const HTML_FILES = ['login.html', 'index.html', 'child.html', 'shared-worker.html', 'compact-app.html'];
const PRELOAD_FILES = ['preload-render.js', 'preload-shared-worker.js', 'compact-app-preload.js'];
const TRUST_WORKER_RE = /^trust-worker\.[0-9a-f]+\.js$/;

function resolveAppDir(arg) {
  if (arg) return path.resolve(arg);
  if (process.env.ZALO_APP_DIR) return path.resolve(process.env.ZALO_APP_DIR);
  try {
    const { APP_DIR } = require('../utils/paths');
    if (APP_DIR && fs.existsSync(APP_DIR)) return APP_DIR;
  } catch (_) { /* not inside zalo-for-linux */ }
  return path.join(os.homedir(), 'Projects', 'zalo-for-linux', 'app');
}

function sourceDir() {
  return process.env.ZALOR_CAPTURE_SRC ? path.resolve(process.env.ZALOR_CAPTURE_SRC) : __dirname;
}

function readSource(rel) {
  return fs.readFileSync(path.join(sourceDir(), rel), 'utf8');
}

// ------------------------------------------------------------------ HTML

const HTML_BLOCK = `<!-- ${BEGIN} --><script src="${HOOK_FILE}"></script><!-- ${END} -->`;
const HTML_BLOCK_RE = new RegExp(`<!-- ${BEGIN} -->[\\s\\S]*?<!-- ${END} -->`, 'g');

function patchHtml(content) {
  if (content.includes(BEGIN)) return { content, status: 'already' };
  const at = content.search(/<script[\s>]/i);
  if (at < 0) return { content, status: 'missing' };
  return { content: content.slice(0, at) + HTML_BLOCK + content.slice(at), status: 'patched' };
}

function revertHtml(content) {
  const next = content.replace(HTML_BLOCK_RE, '');
  return { content: next, status: next === content ? 'clean' : 'reverted' };
}

// --------------------------------------------------------------- preloads

// Embeds redact.js and sink-preload.js as tiny CommonJS modules so the sink can
// require('./redact') without touching the file system at runtime.
function buildPreloadBlock(redactSrc, sinkSrc) {
  return [
    `\n/* ${BEGIN} (tools/capture in the zalor repo; inert unless ZALOR_CAPTURE is set) */`,
    ';(function () {',
    '  try {',
    '    if (typeof require !== "function" || typeof window === "undefined") return;',
    '    var __zcReq = require;',
    '    var __zcMods = {};',
    '    function __zcDefine(name, fn) {',
    '      var module = { exports: {} };',
    '      fn(module, module.exports, function (n) { return n === "./redact" ? __zcMods["./redact"] : __zcReq(n); });',
    '      __zcMods[name] = module.exports;',
    '    }',
    '    __zcDefine("./redact", function (module, exports, require) {',
    redactSrc,
    '    });',
    '    __zcDefine("./sink-preload", function (module, exports, require) {',
    sinkSrc,
    '    });',
    '    __zcMods["./sink-preload"].install({',
    '      require: function (n) { return n === "./redact" ? __zcMods["./redact"] : __zcReq(n); },',
    '      window: window,',
    '      process: process',
    '    });',
    '  } catch (error) {',
    '    try { console.error("[zalor-capture] preload block failed:", error && error.message); } catch (_) {}',
    '  }',
    '})();',
    `/* ${END} */\n`,
  ].join('\n');
}

const JS_BLOCK_RE = new RegExp(`\\n?/\\* ${BEGIN}[\\s\\S]*?/\\* ${END} \\*/\\n?`, 'g');

function patchPreload(content, block) {
  if (content.includes(BEGIN)) {
    const stripped = content.replace(JS_BLOCK_RE, '');
    const next = stripped + block;
    return { content: next, status: next === content ? 'already' : 'updated' };
  }
  return { content: content + block, status: 'patched' };
}

function revertJs(content) {
  const next = content.replace(JS_BLOCK_RE, '');
  return { content: next, status: next === content ? 'clean' : 'reverted' };
}

// ----------------------------------------------------------- trust worker

const WORKER_PRELUDE =
  `/* ${BEGIN} */try{if(/(?:^#|&)zalor-capture(?:&|$)/.test(String(self.location.hash||""))){importScripts("${HOOK_FILE}")}}catch(e){}/* ${END} */\n`;

function patchWorker(content) {
  if (content.includes(BEGIN)) return { content, status: 'already' };
  return { content: WORKER_PRELUDE + content, status: 'patched' };
}

// ------------------------------------------------------------------- main

function listTargets(appDir) {
  const pcDist = path.join(appDir, 'pc-dist');
  const mainDist = path.join(appDir, 'main-dist');
  const html = HTML_FILES.map((f) => path.join(pcDist, f)).filter((f) => fs.existsSync(f));
  const preloads = PRELOAD_FILES.map((f) => path.join(mainDist, f)).filter((f) => fs.existsSync(f));
  const workers = fs.existsSync(pcDist)
    ? fs.readdirSync(pcDist).filter((f) => TRUST_WORKER_RE.test(f)).map((f) => path.join(pcDist, f))
    : [];
  return { pcDist, mainDist, html, preloads, workers, hook: path.join(pcDist, HOOK_FILE) };
}

function writeIfChanged(file, before, after) {
  if (before === after) return false;
  fs.writeFileSync(file, after, 'utf8');
  return true;
}

function apply(appDir) {
  const t = listTargets(appDir);
  if (!fs.existsSync(t.pcDist) || !fs.existsSync(t.mainDist)) {
    throw new Error(`Not an extracted Zalo app dir (missing pc-dist/ or main-dist/): ${appDir}`);
  }
  const required = ['login.html', 'index.html', 'shared-worker.html'];
  const missingHtml = required.filter((f) => !t.html.some((h) => path.basename(h) === f));
  if (missingHtml.length) throw new Error('Missing entry pages: ' + missingHtml.join(', '));
  if (!t.preloads.some((p) => path.basename(p) === 'preload-render.js')) throw new Error('Missing main-dist/preload-render.js');

  const hookSrc = readSource(path.join('hooks', HOOK_FILE));
  const block = buildPreloadBlock(readSource(path.join('lib', 'redact.js')), readSource(path.join('lib', 'sink-preload.js')));

  fs.writeFileSync(t.hook, hookSrc, 'utf8');
  logger.dim(`Installed pc-dist/${HOOK_FILE}`);

  for (const file of t.html) {
    const before = fs.readFileSync(file, 'utf8');
    const { content, status } = patchHtml(before);
    if (status === 'missing') throw new Error(`No <script> tag in ${path.basename(file)}`);
    writeIfChanged(file, before, content);
    logger.dim(`${path.basename(file)}: ${status}`);
  }
  for (const file of t.preloads) {
    const before = fs.readFileSync(file, 'utf8');
    const { content, status } = patchPreload(before, block);
    writeIfChanged(file, before, content);
    logger.dim(`${path.basename(file)}: ${status}`);
  }
  if (!t.workers.length) logger.warn('No pc-dist/trust-worker.*.js found; trust wasm export capture disabled');
  for (const file of t.workers) {
    const before = fs.readFileSync(file, 'utf8');
    const { content, status } = patchWorker(before);
    writeIfChanged(file, before, content);
    logger.dim(`${path.basename(file)}: ${status}`);
  }
  logger.success('zalor capture installed (inert until ZALOR_CAPTURE=1)');
}

function revert(appDir) {
  const t = listTargets(appDir);
  let changed = 0;
  for (const file of t.html) {
    const before = fs.readFileSync(file, 'utf8');
    const { content } = revertHtml(before);
    if (writeIfChanged(file, before, content)) changed++;
  }
  for (const file of [...t.preloads, ...t.workers]) {
    const before = fs.readFileSync(file, 'utf8');
    const { content } = revertJs(before);
    if (writeIfChanged(file, before, content)) changed++;
  }
  if (fs.existsSync(t.hook)) { fs.unlinkSync(t.hook); changed++; }
  logger.success(changed ? `zalor capture removed (${changed} files)` : 'zalor capture was not installed');
}

// Rows of [file, installed] plus a `state` per file: `installed`, `absent`,
// or `outdated` (installed from older hook/redaction sources than the ones in
// this checkout; an outdated sink would redact with old rules). Sets
// process.exitCode = 1 unless everything is installed and current, so
// `--status` can gate a capture (zalor-capture-run does).
function status(appDir, { setExitCode = true } = {}) {
  const t = listTargets(appDir);
  const rows = [];
  let hookSrc = null;
  let block = null;
  try {
    hookSrc = readSource(path.join('hooks', HOOK_FILE));
    block = buildPreloadBlock(readSource(path.join('lib', 'redact.js')), readSource(path.join('lib', 'sink-preload.js')));
  } catch (_) { /* sources not found: only presence is checked */ }
  const state = (installed, current) => (!installed ? 'absent' : current === false ? 'outdated' : 'installed');
  const hookOn = fs.existsSync(t.hook);
  rows.push([`pc-dist/${HOOK_FILE}`, hookOn, state(hookOn, hookOn && hookSrc !== null ? fs.readFileSync(t.hook, 'utf8') === hookSrc : null)]);
  for (const f of t.html) {
    rows.push([path.relative(appDir, f), fs.readFileSync(f, 'utf8').includes(BEGIN), null]);
  }
  for (const f of t.preloads) {
    const c = fs.readFileSync(f, 'utf8');
    const on = c.includes(BEGIN);
    rows.push([path.relative(appDir, f), on, state(on, on && block !== null ? c.includes(block) : null)]);
  }
  for (const f of t.workers) rows.push([path.relative(appDir, f), fs.readFileSync(f, 'utf8').includes(BEGIN), null]);
  for (const r of rows) if (r[2] === null) r[2] = r[1] ? 'installed' : 'absent';
  const required = ['login.html', 'index.html', 'shared-worker.html', 'preload-render.js'];
  const missing = required.filter((b) => !rows.some((r) => path.basename(r[0]) === b));
  for (const [name, , st] of rows) logger.info(`${st.padEnd(9)}  ${name}`);
  for (const m of missing) logger.info(`missing    ${m}`);
  const ok = rows.length > 0 && !missing.length && rows.every((r) => r[2] === 'installed');
  if (!ok) logger.warn(rows.some((r) => r[2] === 'outdated') ? 'capture patch is outdated: re-run patch-zalor-capture.js' : 'capture patch is not fully installed');
  if (setExitCode && !ok) process.exitCode = 1;
  rows.ok = ok;
  return rows;
}

async function main(...argv) {
  const args = argv.length ? argv : process.argv.slice(2);
  const flags = args.filter((a) => typeof a === 'string' && a.startsWith('--'));
  const positional = args.filter((a) => typeof a === 'string' && !a.startsWith('--'));
  const appDir = resolveAppDir(positional[0]);
  if (flags.includes('--revert')) return revert(appDir);
  if (flags.includes('--status')) return status(appDir);
  return apply(appDir);
}

if (require.main === module) {
  main().catch((error) => {
    logger.error('zalor capture patch failed:', error.message);
    process.exit(1);
  });
}

module.exports = { main, apply, revert, status, patchHtml, revertHtml, patchPreload, revertJs, patchWorker, buildPreloadBlock, BEGIN, END };
