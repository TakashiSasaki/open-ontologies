# Development

- Static application shell in web/, served by Caddy; no bundler or package install required.
- All web assets must remain public; MCP and health endpoint access policies are separate.
- Service worker caches only the explicit public shell allowlist, never MCP, health, OAuth or POST traffic.
- Keep compatibility.json as the frozen proxy v0.1.0 historical baseline. Current facts
  come from the separately published allowlisted service.json; show observation times
  and stale/failure states. Never commit runtime observations or configuration.
- Serve web/ through an immutable release and atomic current symlink. Do not point
  the live Caddy site at the editable worktree. Refresh read-only site metadata only;
  the RDF export scheduler remains undecided.
- Generate PNG icons using scripts/generate-web-icons.py (Python standard library).
- Validate JS syntax, manifest/icon integrity, responsive rendering, and service worker/offline behavior when changing the page.
- On shell changes, bump both the worker cache and CSS/JS query versions in every
  HTML page and the worker allowlist; verify upgrade from the prior cached shell.
- Export code and templates live here; generated content/history lives in the independent
  open-ontologies-exports repository. Serve only validated committed content through
  the release directory, never Git metadata, databases or runtime config.
- Public interactive browsing and private calculations were authorized on 2026-11-06.
  Browser requests may use only the dedicated `/web-api/v1/` read-only service,
  never arbitrary native REST, MCP or shared-store mutations. Caddy keeps the
  existing MCP source restrictions; the public web API has no source filter.
  Never cache API results or user input, and preserve private-worker isolation.
- Keep the site on the independent `site` branch of `TakashiSasaki/open-ontologies`.
  Push only that branch for website changes, then deploy the same commit from
  its `web/` subtree using `deploy/rootfs/rollout`. See `deploy/rootfs/README.md`.
  Caddy and the observation timer run entirely from the root filesystem.
  Keep generated RDF and its separate export history out of this branch.
  Read-only export is authorized. Export scheduling and publication remain disabled.
- Canonical check: `make check PYTHON=<export-venv>/bin/python`.
