# Development

- Static landing page in web/, served by Caddy; no bundler or package install required.
- All web assets must remain public; MCP and health endpoint access policies are separate.
- Service worker caches only the explicit public shell allowlist, never MCP, health, OAuth or POST traffic.
- Keep dates and compatibility claims attributed to the frozen proxy v0.1.0 baseline.
- Generate PNG icons using scripts/generate-web-icons.py (Python standard library).
- Validate JS syntax, manifest/icon integrity, responsive rendering, and service worker/offline behavior when changing the page.
