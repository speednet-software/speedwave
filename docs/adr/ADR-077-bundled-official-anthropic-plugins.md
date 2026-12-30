# ADR-077: Bundle Official Anthropic Claude Code Plugins

**Status:** Accepted

**Date:** 2026-07-05

> **Amendment (2026-07-17):** The decision assumed `claude plugin install <name>@claude-plugins-official` works in a fresh home. It does not: Claude Code seeds the official-marketplace registration only during interactive first launch — never from headless sessions or `claude plugin` CLI calls — so in a fresh per-project home every bundled install fails with "Plugin not found in marketplace", and the error's suggested remedy (`marketplace update`) fails on the same missing registration.[^9] Verified live on Claude Code 2.1.206: only projects where the user happened to run the interactive CLI ever acquired the marketplace. The entrypoint now bootstraps it — an idempotent `claude plugin marketplace add anthropics/claude-plugins-official` immediately before the first actual install, skipped entirely when `known_marketplaces.json` already lists the marketplace (so restarts pay no network call), attempted at most once per start, non-fatal and diagnostics-logged on failure. A custom `SPEEDWAVE_BUNDLED_PLUGIN_MARKETPLACE` is not bootstrapped: its source repo is unknown to the entrypoint.

> **Amendment (2026-09-16):** `claude plugin list --json` was itself a defect, unrelated to the marketplace-bootstrap problem above: a short-lived Claude Code CLI command started while a claude.ai sign-in is stored and the access token has expired sends an OAuth refresh during startup and can exit before the reply is saved, and by then the server has rotated the refresh token, so the next Claude Code process (the one starting the actual session) is rejected and the stored sign-in is cleared. The entrypoint's `timeout 30 claude plugin list --json` was exactly such a command (observed exiting at ~0.8s on Claude Code 2.1.267, not documented upstream). The install-set check here and the retired-plugin check (ADR-087) now read Claude Code's own install record instead, `${HOME}/.claude/plugins/installed_plugins.json` (a `plugins` map keyed by `name@marketplace`, each value an array of per-scope install records; observed on Claude Code 2.1.267, not documented upstream), so the entrypoint no longer starts a Claude Code process merely to answer "is this plugin installed". `claude plugin install`, `claude plugin uninstall` and `claude plugin marketplace add` still wait for their reply and are unaffected by this amendment.

> **Amendment (2026-10-10):** Claude Code 2.1.292 added `--marketplace <source>` to `claude plugin install`: "adds the marketplace if needed, under the same policy checks as `claude plugin marketplace add`, then installs the plugin from it".[^10] The entrypoint's own bootstrap from the 2026-07-17 amendment is replaced with this one flag: for the official marketplace it now runs `claude plugin install <name> --marketplace anthropics/<marketplace>` (the bare plugin name: combining `<name>@<marketplace>` with `--marketplace` is refused with "Name the marketplace once: `<plugin>@<marketplace>`, or `claude plugin install <plugin> --marketplace <source>`", verified live on 2.1.295). The `known_marketplaces.json` read and the `_mp_add_attempted` once-per-start guard are gone; Claude Code itself now decides whether the marketplace needs adding on every call, at the cost of that check running on every not-yet-installed plugin instead of once per start. A custom `SPEEDWAVE_BUNDLED_PLUGIN_MARKETPLACE` still gets no `--marketplace` flag: its source repo is unknown to the entrypoint, unchanged from the original decision. This requires the Claude Code pin to be at least 2.1.292; `defaults.rs::CLAUDE_VERSION` and `containers/entrypoint.sh` are both covered by the claude image's `hash_inputs` (`build.rs::IMAGES`), so a pin bump and this entrypoint change ship in the same image rebuild (images-builds rules). An image left stale behind an older pin is the pre-existing, unrelated version-skew case the entrypoint already only warns about (`containers/entrypoint.sh`'s `installed_version != CLAUDE_VERSION` check), not a path this change introduces.

> **Amendment (2026-12-21):** On Claude Code 2.1.352 the rig e2e (probe runs 50770136499 and 50875966672, Windows) showed chat sessions dying with `MCP config file not found`, because the bundled installs ran 30 to 60 s longer than on 2.1.322, and the Desktop log showed one marketplace clone directory (`marketplaces/anthropics-claude-plugins-official..~<random>`) per bundled plugin. Run against a stub git remote in a clean home, `--marketplace` cloned once on both 2.1.322 and 2.1.352, so why the per-plugin clone happened in the container is not established. The 2026-10-10 amendment is therefore reverted in `containers/entrypoint.sh`: the entrypoint adds the official marketplace once (`claude plugin marketplace add anthropics/<marketplace>`, 150 s), skipped when `${HOME}/.claude/plugins/known_marketplaces.json` names it, then installs each plugin as `<name>@<marketplace>` (120 s each), and writes `mcp-config.json` before any install. Probe run 50898787174 passed on both rigs. Known limit: a marketplace that `known_marketplaces.json` names but whose clone is missing is not re-added; each install then fails non-fatally and is retried at the next start.

## Context

Claude Code supports a plugin system whose components (skills, commands, agents, hooks, LSP servers) install from marketplaces.[^1] Anthropic publishes a first-party marketplace, `claude-plugins-official`, from which plugins install via `claude plugin install <name>@<marketplace>`.[^2] We want a curated set of these official plugins available and enabled by default the moment a user launches Speedwave, while leaving the user free to disable any (or add their own).

The Speedwave claude container is hardened (read-only root filesystem, `cap_drop: ALL`, `no-new-privileges`, UID 1000) but **has outbound internet egress by design** — only the `office` worker runs on an egress-less network (ADR-055). Verified live: `curl https://github.com` returns 200 from inside the container. The `~/.claude` home is a per-project host bind mount, so plugin installs and enable/disable state persist across restarts.

## Decision

**Install the bundled plugins at container start via `claude plugin install`, from the entrypoint.** The entrypoint reads the currently-installed set once (`claude plugin list --json`) and runs `claude plugin install <name>@claude-plugins-official` only for names in `defaults::BUNDLED_PLUGINS` that are not already present. Skipping already-installed plugins is what makes a user `/plugin disable` survive a restart: `claude plugin install` re-enables a plugin, so reinstalling one the user had disabled would silently re-enable it. Each install is bounded by `timeout` and non-fatal — a failure (e.g. GitHub unreachable) logs a warning with the captured error and never blocks the session. The plugin list and marketplace reach the container as the `SPEEDWAVE_BUNDLED_PLUGINS` / `SPEEDWAVE_BUNDLED_PLUGIN_MARKETPLACE` env vars, rendered from the SSOT const into the compose template; both are in `RESERVED_ENV_KEYS` so a repo `.speedwave.json` cannot redirect which plugins install.

`claude plugin install` enables a plugin on install; a later user `/plugin disable` writes `enabledPlugins: false` at user scope, which persists across restarts and updates.[^3] We do **not** write the enablement ourselves and do **not** ship any managed-settings file — versions are not pinned, so users may add or update plugins freely.

### The 5 bundled plugins

| Plugin                 | Kind                | License        |
| ---------------------- | ------------------- | -------------- |
| `frontend-design`      | skills              | Apache-2.0[^4] |
| `feature-dev`          | agents + commands   | Apache-2.0[^4] |
| `claude-md-management` | commands + skills   | Apache-2.0[^4] |
| `superpowers`          | skills + hooks      | MIT[^5]        |
| `typescript-lsp`       | LSP (metadata only) | Apache-2.0[^4] |

### TypeScript language server pre-baked into the image

The `typescript-lsp` plugin ships only an `lspServers` metadata entry pointing at the bare `typescript-language-server` command; it does not fetch the server itself. We therefore pre-bake `typescript-language-server` and `typescript` into the claude image at build time (`npm install -g`, as root, into `/usr/local`), pinned by version via `ARG` so a rebuild is deterministic. Both are Apache-2.0, so redistributing them inside our image is permitted.[^6][^7]

### `php-lsp` excluded

The official `php-lsp` plugin's language server is Intelephense, which is proprietary/freemium: its licence grants only a "personal, non-transferable" right to use the software on the licensee's own devices and prohibits reproducing or distributing any part of it.[^8] Bundling or auto-installing Intelephense would be redistribution and is not permitted; in a container the user has no independent install path either. `php-lsp` is dropped.

## Consequences

- Delivery depends on GitHub/marketplace reachability at first start. Because the plugin cache lives on the persistent `~/.claude` mount, only the first project run needs egress; a failed install is a warning, not a blocker.
- Plugin versions are not pinned — a bump upstream may pull a newer plugin. This matches the fact that users can already run `claude plugin update` themselves.
- The pre-baked TypeScript server is version-pinned via `ARG`; bumping it edits the Containerfile and rebuilds the image.
- This mechanism is independent of the Speedwave sibling-repo plugin system (`SPEEDWAVE_PLUGINS`); the two do not interact.

> **Amendment (2026-12-29, [ADR-143](ADR-143-harness-plugins-and-the-harness-protocol.md)):** The entrypoint steps of this ADR (marketplace add, plugin installs, `installed_plugins.json` read) run in `crates/speedwave-runtime/harnesses/claude-code/container/setup.sh`, sourced by `containers/entrypoint.sh`. The Claude Code pin is `version_pin` in `harnesses/claude-code/plugin.json`, not `defaults.rs::CLAUDE_VERSION`.

[^1]: Claude Code plugins overview - https://code.claude.com/docs/en/plugins

[^2]: Discover and install plugins - https://code.claude.com/docs/en/discover-plugins

[^3]: Plugin settings and default enablement - https://code.claude.com/docs/en/settings

[^4]: `claude-plugins-official` marketplace (plugins carry Apache-2.0 LICENSE files) - https://github.com/anthropics/claude-plugins-official

[^5]: superpowers plugin (MIT) - https://github.com/obra/superpowers

[^6]: `typescript-language-server` (Apache-2.0) - https://www.npmjs.com/package/typescript-language-server

[^7]: TypeScript (Apache-2.0) - https://github.com/microsoft/TypeScript/blob/main/LICENSE.txt

[^8]: Intelephense end-user licence (personal, non-transferable; no redistribution) - https://intelephense.com/

[^9]: claude-code issue #66750 — official marketplace auto-seeded only on interactive first launch, no autoheal - https://github.com/anthropics/claude-code/issues/66750

[^10]: Claude Code changelog, version 2.1.292 - https://code.claude.com/docs/en/changelog
