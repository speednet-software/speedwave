# ADR-121: Browser MCP endpoint in the Desktop process

> **Status:** Proposed
> **Date:** 2026-12-10
> **Context:** RM-87100, stage 1 of the browser integration (Epic RM-86955). The agent reads tabs the person added in Chrome through a Speedwave extension. This ADR records where the MCP tools of that integration run and how the hub reaches them. The channel to the extension is [ADR-122](ADR-122-browser-channel-and-pairing.md), the protocol contract [ADR-123](ADR-123-browser-protocol-contract-between-repositories.md), page reading and the journal [ADR-124](ADR-124-page-reading-and-data-protection.md).

## Context

- Every built-in integration so far is a thin TypeScript worker in its own container, reached by the hub at `WORKER_<SVC>_URL` (`.claude/rules/mcp-servers.md`, "New integration = own thin TypeScript worker by default").
- The browser integration has no remote API to wrap. Its counterpart is an extension in the person's browser, reached through a native messaging host[^1] that Chrome starts on the host machine, not in the VM. Whatever answers the hub has to talk to a process on the host, and the decisions (which tab may be read, whether a session exists, what the journal records) belong next to that link.
- Desktop already runs host-side listeners that containers reach: mcp-os (a supervised process, ADR-010) and the PII NER detector, an in-process HTTP service with a host worker lock (ADR-096, `desktop/src-tauri/src/pii_ner_service.rs`).
- Speedwave has no background daemon (ADR-008). The decision for this integration (RM-86955 ticket 00) was to accept a dependency on a running Desktop and record it as debt, not to design for a daemon or a Desktop-less CLI.

## Decision

1. **The MCP endpoint runs in the Desktop process.** It is a Rust HTTP JSON-RPC endpoint (`initialize`, `notifications/initialized`, `tools/list`, `tools/call`, the Streamable HTTP shape the TypeScript workers serve[^2]) on its own host port, built on the PII NER detector pattern: bind through the HostBridge bind helper, the Windows firewall rule, a `RelayedPort` under WSL mirrored networking, a lock and a watchdog. It records itself in `<data_dir>/browser/mcp.lock.json` (`consts::BROWSER_MCP_LOCK_FILE` in `consts::BROWSER_SUBDIR`) in the host worker lock schema, `LockService::BrowserMcp` (`crates/speedwave-runtime/src/host_mcp_process/lock.rs`), with an empty `authToken`.
2. **The hub authenticates with a bearer derived per project.** The bearer is `derive_token("bearer", project, "browser")`, the same derivation as every built-in worker bearer (ADR-116); it is not stored. The endpoint compares `Authorization: Bearer` in constant time against the bearer of each project with the integration enabled and answers `401` without a match. The renderer stages the value as `browser-auth-token` in the `mcp-hub/secrets` slot (`compose/browser.rs::hub_bearer_file`).
3. **The hub sees the endpoint as one more worker.** When `Feature::Browser` is on, the project's `integrations.browser` resolves to enabled and the endpoint lock names a live PID, the renderer adds `WORKER_BROWSER_URL=http://host.docker.internal:<container-facing port>` to `mcp-hub` and appends `browser` to `ENABLED_SERVICES` of `mcp-hub` and `claude` (`crates/speedwave-runtime/src/compose/browser.rs::apply_browser_wiring`). No hub code changes: discovery, the read-only gate (ADR-108), PII tokenization and the audit line run on the browser tools as on any worker.
4. **The integration logic lives in leaf crates without network, windows or file IO; Desktop holds thin adapters.**
   - `crates/browser-protocol` (`speedwave-browser-protocol`): frames, versions, pairing and authentication crypto ([ADR-123](ADR-123-browser-protocol-contract-between-repositories.md)).
   - `crates/browser-policy` (`speedwave-browser-policy`): the tool catalogue (`tools_list`), the session of tabs the person added, `decide` and the teaching texts.
   - `crates/browser-journal` (`speedwave-browser-journal`): the journal record and its one-line encoding ([ADR-124](ADR-124-page-reading-and-data-protection.md)).

   Desktop supplies the endpoint, the browser bridge ([ADR-122](ADR-122-browser-channel-and-pairing.md)), the pairing window and the journal writer. A move of the integration out of Desktop later takes the crates unchanged and rewrites the adapters.

5. **Deviation from the TypeScript worker rule, with a condition.** The browser endpoint is the one built-in integration without a TypeScript worker. The condition is the hub contract test: `crates/browser-policy/tests/contract.rs::the_hub_contract_file_is_current` writes the full `tools/list` result to `mcp-servers/hub/src/contracts/browser-tools.json` and fails on drift (`SPEEDWAVE_REGENERATE=1` rewrites it), `the_hub_error_samples_are_current` does the same for samples of the error results (`browser-error-results.json`), and `mcp-servers/hub/src/browser-contract.test.ts` pushes both through the real hub code: tool discovery (`mergeToolWithMeta`, `validateMergeResult`), the read-only gate and the `buildTeachingMessage` shape, so a catalogue or an error the hub would misread fails in CI. `.claude/rules/mcp-servers.md` names the exception.
6. **P1 is the read-only level.** Stage 1 has one level, `Level::View` (P1): `listTabs`, `readPage` and `screenshot`, all declared with `readOnlyHint: true`[^3]. The hub's read-only mode admits tools with that annotation, so a project in read-only mode keeps P1 and nothing more; the hub code does not change.
7. **Feature flag.** `Feature::Browser` (key `browser`, off by default, `crates/speedwave-runtime/src/feature_flags.rs`) gates the render, the secrets payload and the hub list in one place (the resolved `integrations.browser` requires it). `migrate_legacy_beta` has no exception for it: a config with the old `ui.beta_enabled = true` turns it on like `office` and `telemetry_settings`. The flag only shows the integration; using it still needs the project switch, the extension and a pairing. A repository's `.speedwave.json` cannot enable the integration (the repo layer drops the key).

## Consequences

- The integration works only while Desktop runs. The endpoint runs while `Feature::Browser` is on and at least one project has the integration enabled (`browser/mod.rs::sync_with_active_project`), so the CLI of a project that is not active in Desktop reaches it too (RM-87103). The exception is a project with the PII NER switch on: its detector runs only for the active project, so the endpoint refuses its calls with `PROJECT_NOT_ACTIVE` while another project is active. A render with the integration on and no live endpoint, from the CLI included, leaves the wiring out and logs a warning (`compose/browser.rs::unserved_warning`); the agent then has no browser tools. This is accepted debt (RM-86955 tickets 00 and 01).
- A second implementation language for MCP tools. The contract test and the shared hub path keep it to the tool shape; the endpoint does not use `@speedwave/mcp-shared`, so the teaching-error and result shapes are reproduced in `crates/browser-policy/src/teaching.rs` and `result.rs`.
- No container per project for this integration, and no second contract between a container worker and Desktop.

## Alternatives rejected

- **A thin TypeScript worker in a container, relaying to Desktop.** It makes no decision of its own, costs a container per project and a second contract (worker to Desktop), and Desktop still has to expose an endpoint a container reaches (RM-86955 ticket 02).
- **The logic and the listeners in `speedwave-runtime`.** `speedwave-runtime` has no `axum` or `tokio-tungstenite` and `HostBridge` lives in `desktop/src-tauri/src/bridges/`, so this adds an interface layer and a move for a daemon that has no design yet. Security does not differ between the two, the same code runs in the same Desktop process; testability without Desktop is what the leaf crates give (RM-86955 ticket 01).

[^1]: Chrome starts a native messaging host as a separate process on the user's machine and talks to it over stdin and stdout: https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging

[^2]: MCP tools: `tools/list` and `tools/call`, `outputSchema`, `structuredContent` and `isError` tool execution errors: https://modelcontextprotocol.io/specification/2025-11-25/server/tools

[^3]: MCP tool `annotations` describe tool behaviour and clients treat them as untrusted unless they come from trusted servers: https://modelcontextprotocol.io/specification/2025-11-25/server/tools
