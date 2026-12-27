# Open Ontologies website and RDF browser

Human-facing pages and the installable PWA for
[open-ontologies.moukaeritai.work](https://open-ontologies.moukaeritai.work/).
The site is independent from the generic MCP compatibility proxy and
the native engine fork. Adapter functionality is integrated into the native engine. The site code is MIT;
exported RDF retains the rights and conditions of its respective sources.

Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)

## Navigation

- `/`: dashboard with vocabulary rankings, searchable catalogues and inventory downloads.
- `/explore/`: live name/IRI search and permanent links to groups and resources.
- `/workbench/`: temporary-input validation, conversion, RDFS/OWL-RL, EL and defect analysis.
- `/guide/`: connection setup, endpoint selector, scope limits and FAQ.
- `/tools/`: current names and annotations, profile/search filters and shareable queries.
- `/status/`: observation time, component versions, optional dependency inventory. A successful core check does not imply every tool is ready.
- `/updates/`: dated deployment changes and remaining limitations.

The recommended initial endpoint is `/mcp/core`. The existing `/mcp` full catalog
remains available, along with `/mcp/authoring`, `/mcp/validation`, `/mcp/reasoning`
and `/mcp/data`. Profiles filter discovery; they share a backend and are not tenant
or authorization boundaries. MCP access remains restricted independently from
these public pages. The browser calls only the separate `/web-api/v1/` read-only API. It never calls
MCP, native health, administrative APIs or arbitrary SPARQL.

`onto_status` reports software versions. `onto_version` **writes a labeled store
snapshot**; it is not a version-information query. Tool annotations are advisory,
not permission enforcement. A missing/false read-only hint does not imply that
every invocation writes.

## Static pages and PWA

`web/` is plain HTML/CSS/JavaScript: no bundler, build framework or CDN dependency.
The stable manifest ID, icons and standalone display preserve installability.
The dashboard header and the footer share the browser's one-use install prompt.
When it is unavailable, the buttons open installation instructions. On iOS use
Safari → Share → Add to Home Screen. Standalone launches and the `appinstalled`
event mark both controls as installed.

The worker caches an explicit allowlist of public guide pages and shell assets.
It never caches `/service.json`, RDF exports, MCP, health, OAuth, API or POST
requests. Guides are available offline; live RDF and current observations
require a network connection. Offline/error/stale states are explicit. A record
older than 15 minutes is not shown as a fresh health observation.

`web/compatibility.json` is the frozen initial proxy v0.1.0 record. It is historical
and must not be rewritten to masquerade as a current observation.

## Live browsing and temporary calculations

The separate `open-ontologies-web` binary under `integrations/mcp-adapter`
listens on loopback port 18085. Caddy proxies `/web-api/*` without source restrictions;
existing `/mcp*` filtering is unchanged. Do not proxy the native `/api/*` router.
The service exposes status, the live inventory, fixed-template search, resource details, and calculation over supplied text. Configured graphs alone are public (initially the
same default graph already exported). There is no shared-store edit endpoint.

The catalogue and namespace search prefer vocabulary titles or labels returned
by the live API. In their absence, the site uses a known short name or reads a
name from the IRI, retaining the preceding path segment when the last segment
looks like a version number.

`web/live.js` submits searches on demand, supports paging and an optional 15-second
refresh while visible, and links IRIs within the explorer. Blank-node IDs are shown as values only. Every read
has its observation timestamp; pages are not a transactional multi-query snapshot.
Stored labels and RDF values are rendered as text, never HTML. Labels/values and
page sizes are bounded, with truncation noted. The catalogue refreshes about once a minute while visible. Resource permalinks use an IRI and graph in /explore/. Group links use the graph, namespace and optional kind. They always read the current public graph.

The dashboard ranks the five largest groups by the chosen declaration count.
The bar lengths use log10(1 + count) relative to the largest group. CSV includes
all filtered rows, including collapsed rows. Inventory JSON contains the public
inventory response. Search and detail JSON downloads retain API limits and flags.
For a comparison at `/#audit`, save inventory JSON before a change and open it
locally after the change. The browser compares counts, namespace membership,
ontology IRIs and version IRIs on the same graph. It rejects truncated inventories.
Identical counts do not guarantee identical triples. No history is stored by the site.

Run `python tests/browser_dashboard.py --url https://open-ontologies.moukaeritai.work`
with the browser requirements for live acceptance against a populated graph.

Workbench input is sent only on explicit execution; opening a local file stays
in the browser until then. The server accepts only Turtle/N-Triples text, capped
at 64 KiB/2,000 triples. Each job starts a hash-pinned native worker in fresh memory
state, with a 15-second deadline, 512 MiB address-space limit and at most two jobs.
Conversion also offers RDF/XML, JSON-LD, TriG, N-Quads and OFN outputs. No remote
context fetching, server file paths or persistent saves are available. Results
and diagnostic reports can be downloaded. Computation success is not a claim of
complete OWL support or a verified logical proof. Native caveats are preserved.

No user input or API result is stored in localStorage or the service-worker cache.
The application logs operation/status/duration only, not calculation bodies.
The service uses a separate restricted systemd identity with no production data
mount. Workers isolate application state; they are not per-request VMs. Fixed
query templates, rate/concurrency/size limits bound public usage. Native synchronous
query execution is not canceled merely by an HTTP deadline; that engine limitation
is tracked in the adapter plan. See its `docs/PUBLIC-WEB.md` for the exact contract.

## Current public observations

`scripts/update_site_info.py` uses only loopback discovery, tool lists and
`onto_status`. It bounds response sizes, pagination and timeouts. It selects
public fields explicitly: component versions, counts, tool names/read-only hints,
profile membership and dated optional-dependency states.
It does not copy raw runtime configuration, tool descriptions/schemas, credentials,
server paths, tunnel IDs or full status responses into the website.

On failure it atomically publishes a failed check, preserving the last successful
observation with its original timestamp. A mismatched native-version inventory
is withheld. Optional dependency inventory has its **own** date; it is not
rechecked by the five-minute core observation.

```sh
python3 scripts/update_site_info.py \
  --output /path/to/public-observation/service.json
```

This host runs the two user units in `deploy/open-ontologies-site-status.*`.
Use the [root filesystem installation instructions](deploy/rootfs/README.md#install-the-independent-status-observer).
The timer updates only `service.json` every five minutes.
The observation job does not export RDF, modify the store or start a tunnel.
The timer resumes with the existing lingering user manager on host startup.

## Caddy and atomic publication

Import `deploy/landing.caddy`. The existing site block uses these snippets:

```caddyfile
import open_ontologies_landing /path/to/site/current
import open_ontologies_retired_export
import open_ontologies_site_status /path/to/public-observation
import open_ontologies_public_web
```

`open_ontologies_site_status` exposes only the exact `/service.json` path.
The landing matcher lists public files/pages explicitly. Keep existing MCP
source restrictions and OAuth/API handlers separate. Never serve repository
roots, `.git`, databases, secrets or runtime configuration.

Commit to the independent `site` branch, push that branch to
[`TakashiSasaki/open-ontologies`](https://github.com/TakashiSasaki/open-ontologies/tree/site)
and [publish the same commit](deploy/rootfs/README.md#publish-a-site-change).
The publisher installs the committed `web/` tree on the root filesystem
and atomically replaces the `current` symlink. No mirror or checkout is used at runtime.
Validate the complete Caddy configuration before reloading. Both page code and
the worker are served with `no-store`; worker cache names must change with shell
updates. Version CSS/JS query strings in every HTML page as well, so an older
cache-first worker cannot mix the new HTML with old shell code on the first visit.

Robots allows the root, explorer and required public assets. API, MCP and health routes stay excluded.

## Archived RDF generation workflow

The former public export is retired. Its toolchain and independent export history are retained for offline reproduction. The website is published from the committed `web/` subtree and reads RDF through the live API.

`scripts/export_web.py` reads the selected graph scopes through the local native
read-only query API. It RDFC-canonicalizes blank nodes using pinned PyOxigraph,
generates static resource pages, graph/namespace navigation, inverse links,
Turtle/N-Quads, provenance and sitemaps, then validates hashes, RDF round trips,
internal links and publication bounds. Navigation links return to the guides,
tool search and service status.

The code/templates are in this repository. Generated `content/` belongs in a
**separate** Git repository. `scripts/record_export.py` commits completed changes
there; unchanged canonical data and generator inputs do not create a new commit.
A validated Git snapshot is materialized into a release before the export's
`current` symlink is replaced. Existing published content survives a failed run.

```sh
python3 -m venv /path/to/export-venv
/path/to/export-venv/bin/pip install -r requirements-export.txt
/path/to/export-venv/bin/python scripts/export_web.py \
  --config /private/export-config.json --report /private/export-report.json
```

Start with `deploy/export.example.json`. The config and reports are private,
outside Git and outside the published directories. Set explicit graph scopes
and count/byte/time limits. Record source changes before generating an export
so its generator identity does not carry `.dirty`.

This is a bounded full-snapshot read, not a change-feed implementation. Stable
per-resource files and Git capture changes, but each run still queries the
selected dataset. **An RDF export schedule is not configured.** The five-minute
website observation timer does not regenerate RDF or push to GitHub.

## Validation

Canonical source checks and isolated transaction/observation boundary tests:

```sh
make check PYTHON=/path/to/export-venv/bin/python
```

Optional browser acceptance uses a separate venv with
`requirements-browser.txt` (Playwright 1.64.1) and Chromium:

```sh
/path/to/browser-venv/bin/python -m playwright install chromium --only-shell
/path/to/browser-venv/bin/python tests/browser_site.py \
  --url https://open-ontologies.moukaeritai.work --output /private/site-evidence
/path/to/browser-venv/bin/python tests/browser_live.py \
  --url https://open-ontologies.moukaeritai.work --output /private/live-evidence
/path/to/browser-venv/bin/python tests/browser_export.py \
  --url https://open-ontologies.moukaeritai.work/ontologies/ --output /private/export-evidence
```

`tests/serve_preview.py` serves only the public web/export/observation directories
on loopback for prepublication tests. Browser checks cover navigation, search,
shareable filters, read-only labels, copy/profile selection, 360/390/768px widths,
installation help, stale/failed observations and offline shell behavior. Export
acceptance verifies resource navigation and downloaded dataset hashes. These
checks neither mutate the live store nor call a live MCP tool from a page.

PNG icons can be regenerated with `scripts/generate-web-icons.py`; preserve the
stable app identity and use matching versioned icon URLs when replacing icons.
