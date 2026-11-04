# Open Ontologies landing page

Public landing page and installable PWA for
**https://open-ontologies.moukaeritai.work/**.

This is an independent Git repository. The generic Go MCP compatibility proxy
is maintained separately as `mcp-compat-proxy`; this repository contains no
ontology server or protocol bridge implementation.

## Contents

- `web/`: buildless HTML, CSS, JavaScript, manifest, service worker, and icons.
- `scripts/generate-web-icons.py`: render the SVG originals with Chromium,
  using only the Python standard library. Set `CHROME_BIN` if Chromium is not
  on PATH or in the Playwright cache. Run it after editing the icon artwork.
- `deploy/landing.caddy`: reusable public static-route snippet for Caddy.

The page explains the endpoint, source-based access restrictions, and historical
ChatGPT acceptance. `web/compatibility.json` is a public copy of the proxy's
frozen v0.1.0 environment manifest from commit
`187185e41184c19a37f40892b05e0023f737994d`, SHA-256
`edab499355b7b50bd4faf386a0da6e87a0ab87ef8b6772646f17728c8fa1db20`.
It is a historical record, not a live health monitor. Upstream Open Ontologies
is maintained at https://github.com/fabio-rovai/open-ontologies.

## Serve with Caddy

Import `deploy/landing.caddy` outside site blocks, then import its snippet
inside the existing domain's site block with the absolute `web/` directory:

```caddyfile
import /srv/open-ontologies-site/deploy/landing.caddy

open-ontologies.moukaeritai.work {
    import open_ontologies_landing /srv/open-ontologies-site/web
    # Retain the existing protected /mcp and /health routes here.
    handle {
        respond "Not Found" 404
    }
}
```

Replace the example installation paths with the deployment's checkout path.
The snippet makes only the explicitly listed page/assets public and never
proxies MCP itself. Validate the whole Caddyfile before reloading. Keep the
repository root and runtime credentials outside the public document root.

## Crawler policy

`/robots.txt` allows crawling the canonical `/` landing page and the explicit
CSS/JS/manifest/icon assets needed to render it. All other paths are disallowed,
including `/api`, `/mcp`, `/health`, `/.well-known/`, and the compatibility JSON.
The file is publicly served with `Cache-Control: no-store`. The existing MCP
network access policy remains the actual access control.

## PWA behavior

HTTPS, a manifest with a stable app ID, standalone display mode, 192/512-pixel
PNG icons, a maskable icon, an Apple touch icon, and a service worker are included.
Supported browsers can offer installation; Safari users can use Share → Add to
Home Screen. The installation button uses the browser's prompt when available
and otherwise shows platform instructions. The PWA installs the informational
page, not an MCP client or an ontology server.

The worker caches only an explicit public application-shell allowlist. It
bypasses MCP, health, OAuth, external requests, and all non-GET requests.
Offline navigation shows the cached page. Endpoint use still requires network
access and a permitted source. Compatibility JSON and external links are not
part of the offline shell.

Update the cache version in `web/sw.js` when changing shell assets. HTML,
JavaScript, CSS, the manifest, and the worker are served with `Cache-Control:
no-store` so browsers can discover updates. The worker deliberately manages its
own cache and removes only caches with this site's prefix.

## Verification

Check JS syntax with `node --check web/app.js` and `node --check web/sw.js`.
Validate the manifest, icon dimensions, public route responses and headers,
desktop/mobile layout, clipboard action, installation help, and real service
worker/offline behavior in a browser. The initial deployment was checked with
Chromium 151 on 2026-11-04. This does not establish installation on every browser.
Keep screenshots and runtime evidence outside the source repository.

## Author and license

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

Site code is licensed under the [MIT License](LICENSE). The backend and proxy
remain separate projects with their own source and release histories.

## Service icon

The original artwork is `web/favicon.svg`; PNG and maskable exports are in
`web/icons/`, with a real multi-size `web/favicon.ico` for legacy browsers.
`web/server-icons.json` contains the public MCP implementation icon metadata,
with PNG first and SVG as a scalable alternative. Keep its version queries in
sync with changes to the artwork. The icon images are public static assets;
MCP and application access policies are configured separately.
