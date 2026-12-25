#!/usr/bin/env node
// What the built site does in a real browser, on localhost with the fake backend's made-up data.
//   (cd apps/zalor-web && trunk build --release) && node packaging/web/browser-test.mjs
// SHOTS=<folder> also writes screenshots there; ZALOR_SLOW=4 for a busy machine.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import {serve, browser, sleep} from './harness.mjs';

const dist = path.resolve(process.argv[2] ?? new URL('../../apps/zalor-web/dist', import.meta.url).pathname);
// A copy: the update test changes it.
const site = fs.mkdtempSync(path.join(os.tmpdir(), 'zalor-site-'));
fs.cpSync(dist, site, {recursive: true});
const server = await serve(site);
const b = await browser();

const named = (selector, start) => `[...document.querySelectorAll('#a11y ${selector}')].find(e =>
    (e.getAttribute('aria-label') ?? e.firstChild.data).startsWith(${JSON.stringify(start)}))`;
const chat = named('button', 'Lê Ngọc Hoa');
const has = text => `document.getElementById('a11y').textContent.includes(${JSON.stringify(text)})
    || !!document.querySelector('#a11y [aria-label*=${JSON.stringify(text)}]')`;
const shot = async (page, name) => process.env.SHOTS && page.shot(path.join(process.env.SHOTS, name + '.png'));
const problems = page => page.logs().filter(l => /EXC|^error|LOG error|Content Security Policy/.test(l));

let failed = 0;
const test = async (name, body) => {
    try {
        await body();
        console.log('ok  ', name);
    } catch (error) {
        failed++;
        console.log('FAIL', name, '-', error.message.split('\n').slice(0, 6).join(' | '));
    }
};

const page = await b.page({url: server.url});
await test('it starts, and the mirror has the chat list', async () => {
    await page.wait(chat);
    await shot(page, 'list');
    assert.equal(await page.js(`document.documentElement.lang`), 'en');
});
await test('nothing is kept in storage', async () => {
    assert.deepEqual(await page.js(`[localStorage.length, sessionStorage.length, document.cookie]`), [0, 0, '']);
    assert.deepEqual(await page.js(`indexedDB.databases()`), []);
});
await test('it is installable', async () => {
    await page.wait(`navigator.serviceWorker.controller`);
    const manifest = await page.call('Page.getAppManifest', {});
    assert.deepEqual(manifest.errors, []);
    const {installabilityErrors} = await page.call('Page.getInstallabilityErrors', {});
    // A headless window is "not in the main frame" of a normal profile; nothing else may be wrong.
    assert.deepEqual(installabilityErrors.map(e => e.errorId).filter(e => e !== 'in-incognito'), []);
});
await test('the unread count is in the title', async () => {
    assert.match(await page.js(`document.title`), /^\(\d+\) zalor$/);
});
await test('a screen reader opens a chat, and Back closes it', async () => {
    const before = await page.js(`history.state?.zalor ?? 0`);
    await page.js(`${chat}.click()`);
    await page.wait(`(history.state?.zalor ?? 0) > ${before}`);
    await page.wait(`document.querySelector('#a11y [role=textbox][aria-label]') !== null || document.querySelectorAll('#a11y [role=textbox]').length`);
    await page.js(`history.back()`);
    await page.wait(`(history.state?.zalor ?? 0) === ${before}`);
});
await test('a right click opens the app\'s menu, not the browser\'s', async () => {
    const [x, y] = await page.js(`(() => { const r = ${chat}.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
    await page.click(x, y, 'right');
    await page.wait(has('Mute'), 5000);
    await shot(page, 'menu');
    await page.key('Escape', 'Escape', 27);
    await page.wait(`!(${has('Mute')})`, 5000);
});

// The message box of an open chat, with the keyboard in it.
const openBox = async () => {
    await page.js(`${chat}.click()`);
    const box = `[...document.querySelectorAll('#a11y [role=textbox]')].pop()`;
    await sleep(800);
    const [x, y] = await page.js(`(() => { const r = ${box}.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
    await page.click(x, y);
    await page.wait(`document.activeElement.tagName === 'INPUT' || document.activeElement.tagName === 'TEXTAREA'`, 5000);
};
const picture = event => `(async () => {
    const canvas = new OffscreenCanvas(40, 30);
    canvas.getContext('2d').fillRect(0, 0, 20, 20);
    const data = new DataTransfer();
    data.items.add(new File([await canvas.convertToBlob()], 'a.png', {type: 'image/png'}));
    ${event}
})()`;

await test('a dropped picture waits for the message box', async () => {
    await page.js(picture(`document.getElementById('zalor').dispatchEvent(new DragEvent('drop', {dataTransfer: data, bubbles: true, cancelable: true}));`));
    await page.wait(`!document.getElementById('note').hidden`, 5000);
    assert.match(await page.js(`document.getElementById('note').textContent`), /message box/);
    await openBox();
    await page.wait(has('40×30'), 5000);
    assert.equal(await page.js(`document.getElementById('note').hidden`), true);
});
await test('Vietnamese composed with an input method arrives whole', async () => {
    for (const text of ['t', 'ti', 'tie', 'tiê', 'tiến']) {
        await page.call('Input.imeSetComposition', {text, selectionStart: text.length, selectionEnd: text.length});
        await sleep(100);
    }
    await page.call('Input.insertText', {text: 'tiếng Việt 👋'});
    await page.wait(`[...document.querySelectorAll('#a11y [role=textbox]')].some(e => e.firstChild.data === 'tiếng Việt 👋')`, 5000);
    assert.equal(await page.js(`document.activeElement.getAttribute('aria-label') !== null`), true);
    await shot(page, 'composed');
});
await test('a pasted picture becomes a chip', async () => {
    const chips = `[...document.querySelectorAll('#a11y *')].filter(e => e.firstChild?.data?.includes('40×30')).length`;
    const before = await page.js(chips);
    await page.js(picture(`document.activeElement.dispatchEvent(new ClipboardEvent('paste', {clipboardData: data, bubbles: true, cancelable: true}));`));
    await page.wait(`${chips} > ${before}`, 5000);
});
await test('text shared to the app asks which chat', async () => {
    const tab = await b.page({url: server.url + '?title=Hello&url=https%3A%2F%2Fexample.org%2F'});
    await tab.wait(has('example.org'));
    assert.equal(await tab.js(`location.search`), '');
    await shot(tab, 'share');
});
await test('reduced motion, contrast and Vietnamese are followed', async () => {
    const tab = await b.page({w: 320, h: 568, media: [{name: 'prefers-contrast', value: 'more'}, {name: 'prefers-reduced-motion', value: 'reduce'}, {name: 'prefers-color-scheme', value: 'dark'}],
        init: `Object.defineProperty(navigator, 'language', {get: () => 'vi-VN'})`, url: server.url});
    await tab.wait(chat);
    await tab.wait(`document.documentElement.lang === 'vi'`, 5000);
    await sleep(1500);
    await shot(tab, 'dark-vi-320');
    assert.deepEqual(problems(tab), []);
});
await test('signing out clears the badge and leaves nothing stored', async () => {
    const tab = await b.page({url: server.url});
    await tab.wait(chat);
    await tab.js(`${named('button', 'Bạn Demo')}.click()`);
    await tab.wait(named('*', 'Log out'), 5000);
    await tab.js(`${named('*', 'Log out')}.click()`);
    // It may ask first: the last "Log out" is then the question's.
    await sleep(800);
    await tab.js(`[...document.querySelectorAll('#a11y button')].filter(e => /^Log ?out$/.test(e.getAttribute('aria-label') ?? e.firstChild.data)).pop()?.click()`);
    await tab.wait(`document.title === 'zalor'`, 10000);
    await shot(tab, 'signed-out');
    assert.deepEqual(await tab.js(`[localStorage.length, sessionStorage.length, document.cookie]`), [0, 0, '']);
});
await test('no errors and no policy violations', async () => assert.deepEqual(problems(page), []));

await test('it starts without a network', async () => {
    await page.wait(`caches.keys().then(k => k.length === 1)`);
    server.state.down = true;
    const tab = await b.page({url: server.url});
    await tab.wait(chat);
    await tab.wait(`document.fonts && true`);
    server.state.down = false;
});
await test('a new build replaces the old one, offline too', async () => {
    const old = await page.js(`caches.keys().then(k => k[0])`);
    const open = await b.page({url: server.url});
    await open.wait(chat);
    fs.appendFileSync(path.join(site, 'page.css'), '\n/* second build */\n');
    const worker = path.join(site, 'sw.js');
    fs.writeFileSync(worker, fs.readFileSync(worker, 'utf8').replace(/VERSION = "[0-9a-f]+"/, 'VERSION = "second"'));
    await page.js(`navigator.serviceWorker.getRegistration().then(r => r.update())`);
    await page.wait(`caches.keys().then(k => k.length === 1 && k[0] === 'zalor-second')`);
    assert.notEqual(old, 'zalor-second');
    // The open tab is told.
    await open.wait(`document.getElementById('note').dataset.key === 'update'`, 5000);
    server.state.down = true;
    const tab = await b.page({url: server.url});
    await tab.wait(chat);
    assert.match(await tab.js(`fetch('page.css').then(r => r.text())`), /second build/);
    server.state.down = false;
});

await b.close();
server.close();
fs.rmSync(site, {recursive: true, force: true});
console.log(failed ? `${failed} failed` : 'all passed');
process.exit(failed ? 1 : 0);
