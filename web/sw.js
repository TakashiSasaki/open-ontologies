"use strict";
const PREFIX = "open-ontologies-landing-";
const CACHE = PREFIX + "2026-11-04-v1";
const SHELL = ["/", "/index.html", "/styles.css", "/app.js", "/favicon.svg", "/manifest.webmanifest", "/icons/icon-192.png", "/icons/icon-512.png", "/icons/icon-maskable-512.png", "/icons/apple-touch-icon.png"];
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
  if (event.request.method !== "GET" || url.origin !== self.location.origin || url.search || !ASSETS.has(url.pathname)) return;
  if (url.pathname === "/" || url.pathname === "/index.html") {
    event.respondWith(fetch(event.request).catch(() => caches.match("/")));
  } else {
    event.respondWith(caches.match(event.request).then((saved) => saved || fetch(event.request)));
  }
});
