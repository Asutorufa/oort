/* Minimal, stream-safe Service Worker for Oort PWA installability and static shell caching.
 * Critical rule: NEVER intercept /api/*, SSE event streams, or non-GET requests so streaming
 * responses, tool output, and attachments are never buffered or cached stale.
 */
const CACHE_NAME = "oort-shell-v1";
const SHELL_URLS = ["/", "/manifest.webmanifest", "/favicon.svg"];

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then((cache) => cache.addAll(SHELL_URLS))
      .catch(() => undefined)
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(keys.filter((k) => k !== CACHE_NAME).map((k) => caches.delete(k))))
      .then(() => self.clients.claim()),
  );
});

self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET") return;

  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;

  // Explicitly bypass all API routes, attachments, and SSE streams (NetworkOnly).
  if (url.pathname === "/api" || url.pathname.startsWith("/api/")) return;
  // Shared pages (#305) can be revoked: never cached, never answered with the app's shell.
  if (url.pathname.startsWith("/s/")) return;
  const accept = req.headers.get("accept") || "";
  if (accept.includes("text/event-stream")) return;

  // Content-hashed static assets: Cache-First with network fill.
  if (url.pathname.startsWith("/assets/") || url.pathname.startsWith("/icons/") || url.pathname === "/apple-touch-icon.png") {
    event.respondWith(
      caches.match(req).then(
        (cached) =>
          cached ||
          fetch(req).then((res) => {
            if (res.ok) {
              const copy = res.clone();
              caches.open(CACHE_NAME).then((cache) => cache.put(req, copy)).catch(() => undefined);
            }
            return res;
          }),
      ),
    );
    return;
  }

  // Navigations & shell files: Network-First with cache fallback.
  if (req.mode === "navigate" || SHELL_URLS.includes(url.pathname)) {
    event.respondWith(
      fetch(req)
        .then((res) => {
          if (res.ok) {
            const copy = res.clone();
            caches.open(CACHE_NAME).then((cache) => cache.put(req, copy)).catch(() => undefined);
          }
          return res;
        })
        .catch(() => caches.match(req).then((cached) => cached || caches.match("/"))),
    );
  }
});
