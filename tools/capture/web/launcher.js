#!/usr/bin/env node
'use strict';

// zalor web capture: drives a headed Chromium on a dedicated profile, records
// Zalo Web traffic through CDP for the page and every worker/iframe, and
// injects the crypto-boundary hooks (hooks/zalor-web-hooks.js). Output is the
// JSONL format of tools/capture (see README.md there), with source:"web".
//
// Usage: see README.md, or `node launcher.js --help`.

const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const { spawn } = require('child_process');
const { CdpPipe } = require('./lib/cdp');
const { createMapper } = require('./lib/cdp-map');
const { openSession, createWriter } = require('./lib/writer');

const HOOK_FILE = path.join(__dirname, 'hooks', 'zalor-web-hooks.js');
const DEFAULT_URL = 'https://chat.zalo.me/';
const INSTRUMENT_PAGE = new Set(['page', 'iframe']);
const INSTRUMENT_WORKER = new Set(['worker', 'shared_worker', 'service_worker']);
const PRINT_HTTP_TYPES = new Set(['XHR', 'Fetch', 'Document', 'EventSource', 'Other', 'Preflight', 'Ping']);

const HELP = `usage: zalor-web-capture --session <name> [options]

  --session NAME     capture session name (output in ~/.local/share/zalor-capture/NAME)
  --raw              write secrets unredacted (session keys, cookies, message text)
  --url URL          start page (default ${DEFAULT_URL})
  --profile DIR      browser profile (default ~/.local/share/zalor-capture-web-profile)
  --browser PATH     Chromium/Chrome binary (default: Playwright's Chromium, then
                     google-chrome-stable / chromium on PATH); env ZALOR_WEB_BROWSER;
                     extra browser flags from env ZALOR_WEB_BROWSER_ARGS
  --out DIR          capture base dir (default ~/.local/share/zalor-capture, or
                     $ZALOR_CAPTURE_DIR)
  --headless         no window (tests and smoke runs only)
  --all-bodies       also store script/style/image/font bodies
  --exit-after SEC   stop by itself after SEC seconds
  --delay-ms MS      hold records MS before writing, for linking (default 1500)
  --verbose          print every request, including static resources
  --quiet            no per-event lines, only the summary
`;

function parseArgs(argv) {
  const o = { raw: false, url: DEFAULT_URL, headless: false, allBodies: false, verbose: false, quiet: false, delayMs: 1500 };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const val = () => {
      if (i + 1 >= argv.length) throw new Error(`${a} needs a value`);
      return argv[++i];
    };
    switch (a) {
      case '--session': o.session = val(); break;
      case '--raw': o.raw = true; break;
      case '--url': o.url = val(); break;
      case '--profile': o.profile = val(); break;
      case '--browser': o.browser = val(); break;
      case '--out': o.out = val(); break;
      case '--headless': o.headless = true; break;
      case '--all-bodies': o.allBodies = true; break;
      case '--exit-after': o.exitAfterMs = Number(val()) * 1000; break;
      case '--delay-ms': o.delayMs = Number(val()); break;
      case '--verbose': o.verbose = true; break;
      case '--quiet': o.quiet = true; break;
      case '-h': case '--help': o.help = true; break;
      default: throw new Error(`unknown argument ${a}`);
    }
  }
  return o;
}

function findBrowser(explicit) {
  const cands = [];
  if (explicit) cands.push(explicit);
  if (process.env.ZALOR_WEB_BROWSER) cands.push(process.env.ZALOR_WEB_BROWSER);
  if (!explicit && !process.env.ZALOR_WEB_BROWSER) {
    try { cands.push(require('playwright').chromium.executablePath()); } catch (_) { /* not installed */ }
    for (const dir of (process.env.PATH || '').split(path.delimiter)) {
      for (const name of ['chromium', 'chromium-browser', 'google-chrome-stable', 'google-chrome']) cands.push(path.join(dir, name));
    }
  }
  for (const c of cands) {
    try { fs.accessSync(c, fs.constants.X_OK); return c; } catch (_) { /* next */ }
  }
  throw new Error('no Chromium found: run `npx playwright install chromium` in tools/capture/web, or pass --browser');
}

function defaultProfile() {
  const dataHome = process.env.XDG_DATA_HOME && path.isAbsolute(process.env.XDG_DATA_HOME)
    ? process.env.XDG_DATA_HOME : path.join(os.homedir(), '.local', 'share');
  return path.join(dataHome, 'zalor-capture-web-profile');
}

function hookSource(cfg) {
  const src = fs.readFileSync(HOOK_FILE, 'utf8');
  return `(function () { var __zalorWebCfg = ${JSON.stringify(cfg)};\n${src}\n})();\n//# sourceURL=zalor-web-hooks.js`;
}

function clock(t) {
  const d = new Date(t);
  const p = (n, w = 2) => String(n).padStart(w, '0');
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
}

// One line per record, without secrets: kind plus path, cmd or hook name.
function createPrinter({ verbose, quiet, write = (s) => process.stdout.write(s) }) {
  const reqs = new Map();
  const width = () => (process.stdout.isTTY ? process.stdout.columns || 160 : 1000);
  return function print(out) {
    if (quiet) return;
    let detail = '';
    switch (out.kind) {
      case 'http.request': {
        if (!verbose && out.resource_type && !PRINT_HTTP_TYPES.has(out.resource_type)) return;
        reqs.set(out.id, `${out.host || ''}${out.path || ''}`);
        detail = `${out.method} ${out.host || ''}${out.path || ''}${out.plain_seq ? ' [session plain]' : ''}${out.encrypt_param_seq ? ' [param plain]' : ''}`;
        break;
      }
      case 'http.response': {
        const p = reqs.get(out.id);
        if (p === undefined) return;
        reqs.delete(out.id);
        detail = `${out.status === undefined ? '-' : out.status}${out.error ? ' ' + out.error : ''}${out.incomplete ? ' incomplete' : ''} ${p}`;
        break;
      }
      case 'ws.send': case 'ws.recv': {
        const h = out.header || {};
        detail = `${out.sock} cmd=${h.cmd} sub=${h.subCmd} len=${out.len}`;
        if (out.decoded) detail += ` enc=${out.decoded.encrypt} ${out.decoded.ok ? 'ok' : 'FAIL'}:${out.decoded.stage}`;
        if (out.opcode !== 2) detail = `${out.sock} opcode=${out.opcode} len=${out.len}`;
        break;
      }
      case 'ws.open': detail = `${out.sock} ${String(out.url).split('?')[0]}`; break;
      case 'ws.close': case 'ws.error': detail = `${out.sock}`; break;
      case 'hook.installed': detail = `${out.fn}${out.global ? ' ' + out.global : ''}${out.hooks ? ' ' + out.hooks.join(',') : ''}`; break;
      case 'hook.status': detail = `${out.fn} arrays=${out.arrays} runtimes=${out.runtimes} shapes=${(out.shapes || []).join(',') || 'none'}`; break;
      case 'api.encrypt_param': detail = String(out.api_name); break;
      case 'api.request': detail = `cmd=${out.cmd_id} ${out.url ? String(out.url).split('?')[0] : (out.endpoint && out.endpoint.path) || ''}`; break;
      case 'login.step': detail = `${out.step_source || ''} ${out.step}`; break;
      case 'webcrypto.decrypt': case 'webcrypto.encrypt': detail = `${out.alg} in=${out.input && out.input.len} out=${out.output && out.output.len}${out.inflated ? ' inflated:' + (out.inflated.codec || 'fail') : ''}`; break;
      case 'webcrypto.import_key': detail = `${out.alg} ${out.key_data && out.key_data.len}B`; break;
      case 'wasm.instantiate': detail = `${out.module} exports=${out.export_count}`; break;
      case 'wasm.call': detail = `${out.module}.${out.export}`; break;
      case 'di.call': detail = `${out.service}.${out.fn}`; break;
      case 'target.attach': case 'target.detach': detail = `${out.target.type} ${String(out.target.url || '').split('?')[0]}`; break;
      case 'page.navigate': detail = String(out.url).split('?')[0]; break;
      case 'capture.error': detail = `${out.where}: ${String(out.error).split('\n')[0]}`; break;
      default: break;
    }
    const line = `${clock(out.t)}  ${String(out.ctx).padEnd(26)} ${out.kind.padEnd(20)} ${detail}`;
    write(line.slice(0, width()) + '\n');
  };
}

function summary(stats, info) {
  const lines = [];
  lines.push('');
  lines.push(`zalor web capture: ${info.reason}`);
  lines.push(`session ${info.session} (${info.mode}) in ${info.sessionDir}`);
  lines.push('');
  lines.push('records by kind:');
  let total = 0;
  for (const [k, n] of stats.counts) { lines.push(`  ${String(n).padStart(7)}  ${k}`); total += n; }
  lines.push(`  ${String(total).padStart(7)}  total`);
  const d = stats.decode;
  if (d.ok || d.failed) {
    lines.push('');
    lines.push(`ws.recv decoded: ${d.ok} ok, ${d.failed} failed; stages: ${[...d.stages].map(([s, n]) => `${s}=${n}`).join(' ')}`);
  }
  lines.push('');
  lines.push('targets attached: ' + ([...info.targetTypes].map(([t, n]) => `${t}=${n}`).join(' ') || 'none'));
  lines.push('hooks installed:');
  if (!stats.hooks.size) lines.push('  (none)');
  for (const [fn, ctxs] of stats.hooks) lines.push(`  ${fn.padEnd(18)} ${[...ctxs].join(', ')}`);
  lines.push('');
  lines.push('files:');
  for (const f of stats.files) lines.push(`  ${String(f.records).padStart(7)}  ${f.file}`);
  return lines.join('\n') + '\n';
}

// Starts a capture. Returns {done, stop}. `done` resolves to
// {stats, sessionDir, reason} after the browser is gone and files are closed.
async function start(opts) {
  if (!opts.session) throw new Error('--session is required');
  const mode = opts.raw ? 'raw' : 'redact';
  const browserPath = findBrowser(opts.browser);
  const profile = path.resolve(opts.profile || defaultProfile());
  fs.mkdirSync(profile, { recursive: true, mode: 0o700 });
  fs.chmodSync(profile, 0o700);
  const sess = openSession({ session: opts.session, mode, baseDir: opts.out, extraMeta: { url: opts.url, headless: !!opts.headless } });
  const print = opts.print || createPrinter(opts);
  const userOnRecord = opts.onRecord;
  const writer = createWriter({
    sessionDir: sess.sessionDir, mode, salt: sess.salt, scrub: sess.scrub, delayMs: opts.delayMs === undefined ? 1500 : opts.delayMs,
    onRecord: (out, rec) => { print(out); if (userOnRecord) userOnRecord(out, rec); }
  });

  const binding = '__zwc' + crypto.randomBytes(6).toString('hex');
  const source = hookSource({ binding, mode, statusMs: opts.hookStatusMs || 20000 });

  const args = [
    `--user-data-dir=${profile}`,
    '--remote-debugging-pipe',
    '--no-first-run',
    '--no-default-browser-check',
    '--password-store=basic',
    '--disable-session-crashed-bubble',
    '--hide-crash-restore-bubble'
  ];
  if (opts.headless) args.push('--headless=new');
  if (opts.extraBrowserArgs) args.push(...opts.extraBrowserArgs);
  // Extra flags from the environment, e.g. `--no-sandbox` on CI runners where Ubuntu's AppArmor
  // blocks the unprivileged user namespaces Chrome's sandbox needs.
  if (process.env.ZALOR_WEB_BROWSER_ARGS) args.push(...process.env.ZALOR_WEB_BROWSER_ARGS.split(/\s+/).filter(Boolean));
  args.push('about:blank');
  const logFd = process.env.ZALOR_WEB_BROWSER_LOG ? fs.openSync(process.env.ZALOR_WEB_BROWSER_LOG, 'a', 0o600) : 'ignore';
  const child = spawn(browserPath, args, { stdio: ['ignore', logFd, logFd, 'pipe', 'pipe'], detached: false });
  const cdp = new CdpPipe(child.stdio[3], child.stdio[4]);
  const send = (method, params, sessionId) => cdp.send(method, params, sessionId);

  const targets = new Map(); // sessionId -> target
  const targetTypes = new Map();
  const browserTarget = { key: 'browser', sessionId: null, type: 'browser', id: 'browser', shortId: String(child.pid), url: null };
  let navigated = false;
  let attachedAny = false;
  let stopping = null;
  let exitTimer = null;
  let resolveDone;
  const done = new Promise((r) => { resolveDone = r; });

  const mapper = createMapper({
    emit: (target, kind, fields, t) => writer.add(target, kind, fields, t),
    cdp: (sessionId, method, params) => send(method, params, sessionId),
    allBodies: !!opts.allBodies
  });

  const ticker = setInterval(() => writer.tick(false), 100);

  const autoAttach = (sessionId) => send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true, filter: [{ type: 'tab', exclude: true }, {}] }, sessionId);

  // Workers paused by waitForDebuggerOnStart cannot run Runtime.evaluate
  // until they are resumed (the call blocks). So: break before the first
  // script with an instrumentation breakpoint, resume, inject the hooks while
  // paused there, then remove the breakpoint and continue.
  async function injectWorker(target, waiting) {
    const sid = target.sessionId;
    const evaluate = async () => {
      const r = await send('Runtime.evaluate', { expression: source, silent: true }, sid);
      if (r.exceptionDetails) writer.add(target, 'capture.error', { via: 'launcher', where: 'worker.inject', error: String(r.exceptionDetails.text) });
    };
    if (!waiting) {
      await evaluate();
      writer.add(target, 'capture.note', { via: 'launcher', where: 'worker.inject', note: 'worker was already running; hooks injected late' });
      return;
    }
    const paused = new Promise((resolve) => { target.onPaused = resolve; });
    await send('Debugger.enable', {}, sid);
    const { breakpointId } = await send('Debugger.setInstrumentationBreakpoint', { instrumentation: 'beforeScriptExecution' }, sid);
    await send('Runtime.runIfWaitingForDebugger', {}, sid);
    const hit = await Promise.race([paused.then(() => true), new Promise((r) => setTimeout(() => r(false), 5000))]);
    target.onPaused = null;
    try {
      await evaluate();
    } finally {
      await send('Debugger.removeBreakpoint', { breakpointId }, sid).catch(() => {});
      if (hit) await send('Debugger.resume', {}, sid).catch(() => {});
      await send('Debugger.disable', {}, sid).catch(() => {});
    }
    if (!hit) writer.add(target, 'capture.note', { via: 'launcher', where: 'worker.inject', note: 'no instrumentation pause within 5 s; hooks injected late' });
  }

  function instrumentable(info) {
    if (INSTRUMENT_PAGE.has(info.type)) return !/^(?:chrome|chrome-extension|devtools|chrome-untrusted):/i.test(info.url || '');
    if (INSTRUMENT_WORKER.has(info.type)) return /^(?:https?|blob|data):/i.test(info.url || '');
    return false;
  }

  async function setupTarget(sessionId, info, waiting) {
    const type = info.type;
    const target = { key: sessionId, sessionId, type, id: info.targetId, shortId: String(info.targetId).slice(0, 8).toLowerCase(), url: info.url };
    targets.set(sessionId, target);
    const instrument = instrumentable(info);
    if (instrument) targetTypes.set(type, (targetTypes.get(type) || 0) + 1);
    attachedAny = true;
    const steps = [];
    if (instrument) {
      target.instrumented = true;
      writer.add(target, 'capture.start', { via: 'launcher', mode, session: sess.session, capture_version: 1, browser: browserVersion });
      writer.add(target, 'target.attach', { via: 'launcher', waiting: !!waiting, opener: info.openerId ? String(info.openerId).slice(0, 8).toLowerCase() : null });
      // Runtime.enable is needed for Runtime.bindingCalled to be delivered.
      steps.push(send('Runtime.addBinding', { name: binding }, sessionId));
      steps.push(send('Runtime.enable', {}, sessionId));
      steps.push(send('Network.enable', { maxTotalBufferSize: 200 * 1024 * 1024, maxResourceBufferSize: 50 * 1024 * 1024, maxPostDataSize: 4 * 1024 * 1024 }, sessionId));
      if (INSTRUMENT_PAGE.has(type)) {
        steps.push(send('Page.enable', {}, sessionId));
        steps.push(send('Page.addScriptToEvaluateOnNewDocument', { source }, sessionId));
      }
    }
    // Recurse: pages contain iframes and dedicated workers, workers can start
    // their own workers.
    if (type !== 'browser') steps.push(autoAttach(sessionId));
    const results = await Promise.allSettled(steps);
    for (const r of results) {
      if (r.status === 'rejected' && !stopping) writer.add(target, 'capture.error', { via: 'launcher', where: 'attach.' + type, error: String(r.reason && r.reason.message) });
    }
    if (instrument && INSTRUMENT_WORKER.has(type)) {
      await injectWorker(target, waiting).catch((e) => {
        if (!stopping) writer.add(target, 'capture.error', { via: 'launcher', where: 'worker.inject', error: String(e.message) });
      });
    } else if (waiting) {
      await send('Runtime.runIfWaitingForDebugger', {}, sessionId).catch(() => {});
    }
    if (type === 'page' && !navigated && !stopping) {
      navigated = true;
      send('Page.navigate', { url: opts.url }, sessionId).catch((e) => writer.add(target, 'capture.error', { via: 'launcher', where: 'navigate', error: String(e.message) }));
    }
  }

  cdp.on('event', (method, params, sessionId) => {
    if (opts.onCdpEvent) opts.onCdpEvent(method, params, sessionId);
    try {
      if (method === 'Target.attachedToTarget') {
        setupTarget(params.sessionId, params.targetInfo, params.waitingForDebugger).catch(() => {});
        return;
      }
      if (method === 'Target.detachedFromTarget') {
        const t = targets.get(params.sessionId);
        if (t && t.instrumented) writer.add(t, 'target.detach', { via: 'launcher' });
        return;
      }
      const target = sessionId ? targets.get(sessionId) : null;
      if (!target) return;
      if (method === 'Debugger.paused') {
        if (target.onPaused) target.onPaused(params);
        return;
      }
      if (!target.instrumented) return;
      if (method === 'Runtime.bindingCalled') {
        if (params.name !== binding) return;
        for (const line of String(params.payload).split('\n')) {
          if (!line) continue;
          let ev;
          try { ev = JSON.parse(line); } catch (e) { ev = { kind: 'capture.error', where: 'binding.parse', error: String(e.message), len: line.length }; }
          writer.addHookEvent(target, ev);
        }
        return;
      }
      if (method === 'Inspector.targetCrashed') { writer.add(target, 'target.crashed', { via: 'launcher' }); return; }
      mapper.handle(target, method, params);
    } catch (e) {
      writer.add(browserTarget, 'capture.error', { via: 'launcher', where: 'event:' + method, error: String(e && e.stack) });
    }
  });

  let browserExited = false;
  const exited = new Promise((r) => child.on('exit', () => { browserExited = true; r(); }));
  child.on('error', (e) => { process.stderr.write(`browser failed to start: ${e.message}\n`); });
  cdp.on('close', () => { stop(attachedAny ? 'browser closed' : 'browser exited before attaching (profile already in use?)'); });

  let browserVersion = null;
  try {
    const v = await send('Browser.getVersion');
    browserVersion = v.product;
    writer.add(browserTarget, 'capture.start', { via: 'launcher', mode, session: sess.session, capture_version: 1, browser: v.product, ua: v.userAgent, url: opts.url, headless: !!opts.headless });
    await autoAttach(null);
  } catch (e) {
    stop('CDP setup failed: ' + e.message);
  }

  if (opts.exitAfterMs) exitTimer = setTimeout(() => stop(`--exit-after ${opts.exitAfterMs / 1000}s`), opts.exitAfterMs);

  function stop(reason) {
    if (stopping) return stopping;
    stopping = (async () => {
      if (exitTimer) clearTimeout(exitTimer);
      if (!browserExited && !cdp.closed) {
        await mapper.drain(2000);
        try {
          const r = await send('Storage.getCookies', {});
          const zalo = (r.cookies || []).filter((c) => /zalo|zdn|zadn/i.test(c.domain));
          const { cookieRecord } = require('./lib/cdp-map');
          writer.add(browserTarget, 'cookies.snapshot', { via: 'cdp', scope: 'browser', cookies: zalo.map(cookieRecord) });
        } catch (_) { /* browser going away */ }
        send('Browser.close').catch(() => {});
        await Promise.race([exited, new Promise((r) => setTimeout(r, 5000))]);
        if (!browserExited) child.kill('SIGKILL');
      } else {
        await mapper.drain(0);
      }
      clearInterval(ticker);
      writer.add(browserTarget, 'capture.end', { via: 'launcher', reason });
      writer.close();
      if (typeof logFd === 'number') fs.closeSync(logFd);
      const stats = writer.stats();
      const result = { stats, reason, session: sess.session, sessionDir: sess.sessionDir, mode, targetTypes };
      resolveDone(result);
      return result;
    })();
    return stopping;
  }

  return { done, stop, sessionDir: sess.sessionDir, writer, binding };
}

async function main() {
  let opts;
  try { opts = parseArgs(process.argv.slice(2)); } catch (e) {
    process.stderr.write(`${e.message}\n\n${HELP}`);
    process.exit(2);
  }
  if (opts.help) { process.stdout.write(HELP); return; }
  if (!opts.session) { process.stderr.write(`--session is required\n\n${HELP}`); process.exit(2); }
  let cap;
  try { cap = await start(opts); } catch (e) {
    process.stderr.write(`zalor-web-capture: ${e.message}\n`);
    process.exit(1);
  }
  process.stdout.write(`zalor web capture: session ${opts.session} (${opts.raw ? 'RAW, secrets included' : 'redacted'}) -> ${cap.sessionDir}\n`);
  process.stdout.write('Ctrl-C or closing the browser window ends the capture.\n\n');
  let interrupts = 0;
  const onSignal = (sig) => {
    interrupts++;
    if (interrupts > 1) { process.stderr.write('forced exit\n'); process.exit(130); }
    process.stderr.write(`\n${sig}: stopping, flushing...\n`);
    cap.stop(sig);
  };
  process.on('SIGINT', () => onSignal('SIGINT'));
  process.on('SIGTERM', () => onSignal('SIGTERM'));
  process.on('SIGHUP', () => onSignal('SIGHUP'));
  const result = await cap.done;
  process.stdout.write(summary(result.stats, result));
  process.exit(0);
}

module.exports = { start, parseArgs, createPrinter, summary, hookSource, findBrowser };

if (require.main === module) main();
