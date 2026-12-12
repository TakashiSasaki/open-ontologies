# Native fork development

- Read `FORK.md` for the upstream base, integration scope and current verification policy.
- Keep generic MCP protocol translation/profiles (`mcp-compat-proxy`) and the public read-only website/API (`open-ontologies-web`, `site`) separate from the core Rust engine. Do not publish host credentials, actual requests, registries or deployment data.
- **Current policy (2026-12-11+)**: Host execution migrated off Docker containers, and Open Ontologies-specific MCP improvements previously implemented in `integrations/mcp-adapter/` are consolidated directly into the Rust fork (`native-mcp-improvements`). The former 2026-11-05 container-era `adapter-first` split is retained in `FORK.md` as historical context only.
- **Upstream PR hygiene**: Keep Rust engine and MCP commits (`src/`, `tests/`, `docs/tool-reference.md`) strictly single-topic, host-agnostic (zero host-specific domains/paths), and cleanly separated from fork-governance files (`FORK.md`, `AGENTS.md`, `integrations/mcp-adapter/`) so any Rust feature commit can be cherry-picked cleanly onto `upstream/main`.
- `patches/proposed-native/` contains proposals for an older exact base. Preserve their provenance.
- Keep independent fixes in separate commits with focused reproductions and relevant native tests (`cargo clippy --all-targets --features embeddings,plugins,sql -- -D warnings`, Rust MSRV 1.89+ and cross-platform compatibility).
- Preserve upstream versions; identify modified builds with `+local.<short-sha>[.dirty]`. A source patch archive is not a release.
- Preserve upstream MIT notices. For this user's contributions, include:
  `Copyright (c) 2026 佐々木隆志 (Takashi Sasaki) <takashi316@gmail.com> (https://x.com/TakashiSasaki)`.
- Public fork work is authorized; production deployment is a separate operation.
