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

`/robots.txt` allows crawling the canonical `/` landing page, the explicit
CSS/JS/manifest/icon assets needed to render it, and the completed `/ontologies/`
exports. It advertises `/ontologies/sitemap.xml`. Other paths are disallowed,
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

Ontology exports are also outside the offline shell. Browsing an export never
opens an MCP session or calls the live backend.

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

## Ontology website export

The implementation plan is [docs/EXPORT-PLAN.md](docs/EXPORT-PLAN.md).
`scripts/export_web.py` performs a read-only SELECT, parses and canonicalizes
RDF, generates and validates the website, records changed content in the
independent history repository, and atomically selects a committed release.
It does not start a scheduler or push to GitHub.

Install the pinned RDF dependency in a separate virtual environment, then copy
`deploy/export.example.json` to an operator-owned configuration outside Git.
The explicit `graphs` list is the publication scope: `default` means the default
graph, while other entries must be full named-graph IRIs. New named graphs are
not automatically made public. The current initial deployment selects `default`.

```sh
uv venv /data/service-builds/open-ontologies-web-export-venv
uv pip install --python /data/service-builds/open-ontologies-web-export-venv/bin/python -r requirements-export.txt
/data/service-builds/open-ontologies-web-export-venv/bin/python scripts/export_web.py \
  --config /home/ubuntu/mcp-services/open-ontologies/export-web.json \
  --report /data/service-builds/open-ontologies-web-export-report.json
```

The site contains a graph index, namespace-grouped subjects with a search filter,
subject properties and incoming links, provenance/rights information, a sitemap,
per-graph Turtle/N-Quads and a complete selected N-Quads dataset. Original IRIs
are preserved; the website's URLs are navigation, not replacement RDF identities.
Unsafe URL schemes are displayed as text. RDF text is escaped when rendered.
Only selected RDF is exported: SQLite settings, actions, policies, credentials,
server logs and database files are not included. Explicit RDF source/license
statements remain in the data and are displayed; missing statements are not
invented or replaced with the site's MIT license.

The current API still reads the entire selected dataset once per run. This is
**not a native incremental change feed**. Sorting and RDFC-1.0 stabilize repeated
output; observations without data/code/version changes produce no new commit.
Structural blank-node edits can still rename many IDs. CPU time for
canonicalization, input bytes, quad count and generated bytes are bounded;
empty exports require explicit opt-in. Exceptions before recording do not
change Git or the published release. A Git commit failure may leave a dirty
history worktree for inspection; it never publishes uncommitted content.
Publication failure after a successful commit leaves that commit available
for retry and retains the previous public link.

History defaults to `/data/open-ontologies-exports/main/content/`. A clean
worktree and a configured Git author are required. Releases are copied from Git
to `/data/service-exports/open-ontologies/releases/<commit>/`; `current` is
replaced atomically. Old releases remain available for rollback. Execution
reports belong outside both public content and source control. No compression
or automatic release/history pruning is configured.

Import `deploy/exports.caddy` outside Caddy site blocks and add this inside the
existing domain block:

```caddyfile
import open_ontologies_exports /data/service-exports/open-ontologies/current
```

The snippet makes only `/ontologies/` public. It does not change MCP/API access
rules. Validate the complete Caddy configuration before reloading. Never serve
the history repository root. To roll back, atomically point `current` at a
previous validated release; exporting again will select the current history
commit. To publish an earlier snapshot as a new history state, use a reviewed
Git revert rather than resetting or deleting history.

Run `make check PYTHON=/data/service-builds/open-ontologies-web-export-venv/bin/python`.
Tests use disposable history repositories and synthetic RDF, including failure
preservation, graph scopes, blank nodes, typed/language literals, hostile HTML,
deletion, no-op exports, response limits and broken-link detection. They never
write to the production MCP store. `--input-nquads` accepts a completed offline
snapshot for isolated tests. A successful run validates hashes, RDF round trips
and internal links before recording/publishing.

Optional deployed browser acceptance uses a separate environment with
`requirements-browser.txt` and an installed Chromium executable:

```sh
/data/service-builds/open-ontologies-browser-venv/bin/python tests/browser_export.py \
  --url https://open-ontologies.moukaeritai.work/ontologies/ \
  --output /data/service-builds/open-ontologies-web-export-evidence/browser \
  --browser /path/to/headless_shell
```

It checks search, navigation, mobile overflow, public download hashes and the
existing root PWA's offline shell/clipboard/help. It does not call the live API
or establish universal browser installation support. Generator version metadata
uses the latest commit touching its code/assets/dependency pin/license; later
documentation-only commits do not generate an export revision.
