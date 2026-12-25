// The service worker: the app starts without a network. packaging/web/postbuild.py fills in the
// two constants, so that every build is a new worker.
//
// The network always wins while there is one, so a page is never stuck on an old version. The
// cache holds exactly one build's files, taken whole at install and never added to, so that an
// offline start never mixes two builds. Only trunk's hashed files are served from it first.
// Nothing of an account is ever put in it.
const VERSION = "__VERSION__";
const FILES = __FILES__;
const PREFIX = "zalor-";
const CACHE = PREFIX + VERSION;
const HASHED = /-[0-9a-f]{16}(_bg)?\.(js|wasm)$/;
// A network that neither answers nor fails is given up on after this long.
const PATIENCE_MS = 8000;

self.addEventListener("install", (event) => {
    event.waitUntil((async () => {
        const cache = await caches.open(CACHE);
        // Past the browser's HTTP cache, which may hold the last build's page.
        await cache.addAll(FILES.map((file) => new Request(file, { cache: "reload" })));
        await self.skipWaiting();
    })());
});

self.addEventListener("activate", (event) => {
    event.waitUntil((async () => {
        for (const name of await caches.keys()) {
            if (name.startsWith(PREFIX) && name !== CACHE) {
                await caches.delete(name);
            }
        }
        await self.clients.claim();
    })());
});

self.addEventListener("fetch", (event) => {
    const request = event.request;
    const url = new URL(request.url);
    const scope = new URL(self.registration.scope);
    if (request.method !== "GET" || url.origin !== scope.origin
        || !url.pathname.startsWith(scope.pathname)) {
        return;
    }
    // Every page of the app is the one page, whatever was shared in its address.
    const key = request.mode === "navigate" ? "index.html" : request;
    event.respondWith((async () => {
        const cache = await caches.open(CACHE);
        const kept = await cache.match(key, { ignoreSearch: true, ignoreVary: true });
        if (kept && HASHED.test(url.pathname)) {
            return kept;
        }
        const abort = new AbortController();
        const timer = kept && setTimeout(() => abort.abort(), PATIENCE_MS);
        try {
            const response = await fetch(request, { signal: abort.signal, cache: "no-cache" });
            // A server that is down or a captive portal's error: the kept copy is better.
            return response.ok || !kept ? response : kept;
        } catch (error) {
            if (kept) {
                return kept;
            }
            throw error;
        } finally {
            clearTimeout(timer);
        }
    })());
});
