"use strict";
const PREFIX = "open-ontologies-landing-";
const CACHE = PREFIX + "2026-11-04-icons-fa15ea310b57-v2";
const SHELL = ["/", "/index.html", "/styles.css", "/app.js", "/favicon.svg", "/manifest.webmanifest", "/icons/icon-192.png", "/icons/icon-512.png", "/icons/icon-maskable-512.png", "/icons/apple-touch-icon.png"];
SHELL.push("/icons/icon-192.png?v=fa15ea310b57");
SHELL.push("/icons/icon-512.png?v=fa15ea310b57");
SHELL.push("/icons/icon-maskable-512.png?v=fa15ea310b57");
SHELL.push("/favicon.ico", "/favicon.ico?v=fa15ea310b57", "/favicon.svg?v=fa15ea310b57", "/icons/apple-touch-icon.png?v=fa15ea310b57");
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
  // MCP, health, discovery, and all POST requests always use the network.
  if (event.request.method !== "GET" || url.origin !== self.location.origin || !ASSETS.has(url.pathname + url.search)) return;
  if (url.pathname === "/" || url.pathname === "/index.html") {
    event.respondWith(fetch(event.request).catch(() => caches.match("/")));
  } else {
    event.respondWith(caches.match(event.request).then((saved) => saved || fetch(event.request)));
  }
});
