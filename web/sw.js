"use strict";
const PREFIX = "open-ontologies-landing-";
const CACHE = PREFIX + "2026-11-26-contracts-v1";
const SHELL = ["/", "/index.html", "/styles.css", "/app.js", "/favicon.svg", "/manifest.webmanifest", "/icons/icon-192.png", "/icons/icon-512.png", "/icons/icon-maskable-512.png", "/icons/apple-touch-icon.png"];
SHELL.push("/icons/icon-192.png?v=fa15ea310b57");
SHELL.push("/icons/icon-512.png?v=fa15ea310b57");
SHELL.push("/icons/icon-maskable-512.png?v=fa15ea310b57");
SHELL.push("/favicon.ico", "/favicon.ico?v=fa15ea310b57", "/favicon.svg?v=fa15ea310b57", "/icons/apple-touch-icon.png?v=fa15ea310b57");
SHELL.push("/styles.css?v=20261126-contracts1", "/app.js?v=20261126-contracts1");
SHELL.push("/live.js", "/live.js?v=20261126-contracts1");
SHELL.push("/contracts.js", "/contracts.js?v=20261126-contracts1");
const PAGES = new Set(["/contracts/", "/contracts/index.html", "/explore/", "/explore/index.html", "/workbench/", "/workbench/index.html", "/", "/index.html", "/guide/", "/guide/index.html", "/tools/", "/tools/index.html", "/status/", "/status/index.html", "/updates/", "/updates/index.html"]);
for (const path of PAGES) if (!SHELL.includes(path)) SHELL.push(path);
const ASSETS = new Set(SHELL);
self.addEventListener("install", (event) => {
  event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll(SHELL)).then(() => self.skipWaiting()));
});
self.addEventListener("activate", (event) => {
  event.waitUntil(caches.keys().then((keys) => Promise.all(keys.filter((key) => key.startsWith(PREFIX) && key !== CACHE).map((key) => caches.delete(key)))).then(() => self.clients.claim()));
});
self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  // Only the explicitly named public landing-page files enter this cache.
  // Live web API, MCP, health, discovery, and all POST requests always use the network.
  if (event.request.method !== "GET" || url.origin !== self.location.origin || !(ASSETS.has(url.pathname + url.search) || (event.request.mode === "navigate" && PAGES.has(url.pathname)))) return;
  if (PAGES.has(url.pathname)) {
    event.respondWith(fetch(event.request).catch(() => caches.match(url.pathname)));
  } else {
    event.respondWith(caches.match(event.request).then((saved) => saved || fetch(event.request)));
  }
});
