// Maker's Notebook service worker (browser version).
// - Precaches the app shell and every built asset, so it starts offline.
// - Hashed assets: cache first. The page itself: network first, then cache.
// - /api is never cached.
// - Adds COOP/COEP to what it serves, so the page is cross-origin isolated
//   even on a static host that doesn't send those headers (§2.5 R4).
const VERSION = "__VERSION__";
const PRECACHE = __PRECACHE__;
const CACHE = `mn-${VERSION}`;

self.addEventListener("install", (e) => {
  e.waitUntil(
    caches
      .open(CACHE)
      .then((c) => c.addAll(PRECACHE))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(keys.filter((k) => k.startsWith("mn-") && k !== CACHE).map((k) => caches.delete(k))))
      .then(() => self.clients.claim()),
  );
});

function isolate(r) {
  if (!r || r.type === "opaque" || r.status === 0) return r;
  const h = new Headers(r.headers);
  h.set("Cross-Origin-Opener-Policy", "same-origin");
  h.set("Cross-Origin-Embedder-Policy", "require-corp");
  h.set("Cross-Origin-Resource-Policy", "same-origin");
  return new Response(r.body, { status: r.status, statusText: r.statusText, headers: h });
}

self.addEventListener("fetch", (e) => {
  const req = e.request;
  const url = new URL(req.url);
  if (req.method !== "GET" || url.origin !== location.origin || url.pathname.startsWith("/api/")) return;
  if (req.mode === "navigate") {
    e.respondWith(
      fetch(req)
        .then((r) => {
          if (r.ok) {
            const copy = r.clone();
            void caches.open(CACHE).then((c) => c.put("/index.html", copy));
          }
          return isolate(r);
        })
        .catch(() => caches.match("/index.html").then(isolate)),
    );
    return;
  }
  e.respondWith(
    caches.match(req).then((hit) => {
      if (hit) {
        // Stale-while-revalidate for unhashed files (icons, manifest).
        if (!url.pathname.startsWith("/assets/")) e.waitUntil(fetch(req).then((r) => r.ok && caches.open(CACHE).then((c) => c.put(req, r))).catch(() => undefined));
        return isolate(hit);
      }
      return fetch(req).then(isolate);
    }),
  );
});
