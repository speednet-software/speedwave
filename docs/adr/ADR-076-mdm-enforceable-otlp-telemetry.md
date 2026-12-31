# ADR-076: MDM-enforceable OTLP Telemetry

**Status:** Superseded in part by [ADR-131](ADR-131-settings-files-and-the-merge-with-the-managed-config.md): the syntax of the managed config file and the per-block lock rules; and by [ADR-132](ADR-132-settings-plan-and-apply.md): the re-render on every start path, now the one entry `settings::apply_with`. Accepted otherwise (amended by [ADR-121](ADR-121-llm-egress-mdm-key-and-unknown-key-handling.md): unknown keys at the top level of the file are ignored with a warning; amended on 2026-12-18 and 2026-12-23 by the `browser` key, see "The `browser` key"; amended on 2026-12-31: settings from the claude.ai console reach a project without a Speedwave policy, see "Amendment (2026-12-31: organization settings from the claude.ai console)", which supersedes the consequence "Org-policy interaction is a known limitation")

**Date:** 2026-07-04

## Context

Claude Code has a built-in OpenTelemetry (OTLP) exporter driven by environment variables: `CLAUDE_CODE_ENABLE_TELEMETRY` turns it on, `OTEL_EXPORTER_OTLP_ENDPOINT` + exporter/protocol vars route it, and `OTEL_EXPORTER_OTLP_HEADERS` authenticates it.[^1] Speedwave previously only injected `CLAUDE_CODE_ENABLE_TELEMETRY=0` as a compiled default, with no way to configure a collector.

Two capabilities were wanted:

1. **User self-service** — a user points the in-container Claude Code at their own OTLP collector from Settings.
2. **Organization enforcement** — an organization pushes a policy the user **cannot bypass**: force telemetry on/off, force the endpoint, force the privacy gates off.

The hard part is (2). A threat-model pass found that a user could override any Speedwave-forced env var by adding the same key to `claude.env` in `~/.speedwave/config.json` — the user config is the last, unfiltered merge layer. Enforcement therefore needs a mechanism above the user's reach.

This is the **first MDM/policy mechanism** in Speedwave and establishes the pattern for future org-forced policy.

## Decision

**Add a three-layer telemetry config (compiled defaults → user `telemetry` block → MDM system file, per-field, highest) and enforce MDM locks with two mechanisms.**

### MDM channel

An admin/MDM writes a system-level `managed-config.json` at a location only an administrator can write: macOS `/Library/Application Support/Speedwave/managed-config.json`, Windows `%ProgramData%\Speedwave\managed-config.json`.[^2] Speedwave reads it fail-closed — a malformed file is a hard error, never a silent no-op, so an org policy cannot vanish on a typo. **Presence is the lock:** any field the MDM file sets is authoritative; to leave a field user-editable, the MDM omits it. There is no separate `locked` flag, because the merge always gives MDM precedence, so an "editable default" state would be incoherent.

### Dual enforcement

The mandatory hard control is a **native Claude Code `managed-settings.json`**, generated from the MDM-locked keys and mounted read-only at `/etc/claude-code/managed-settings.json`. Claude Code reads that path at the highest precedence — above both process env and user `settings.json` — in every version.[^3] In a `read_only` + `no-new-privileges` + `cap_drop: ALL` container running as UID 1000, a `:ro` mount of a host-owned file cannot be edited, remounted, or out-precedenced from inside. A new `SecurityCheck` rule (`MANAGED_SETTINGS_MOUNT`) enforces that the mount is `:ro`, at the exact target, and sourced only from `<data_dir>/claude-managed/<project>/`.

The managed-settings mount is the load-bearing control because the relative precedence of a process env var versus a user `settings.json` `env` block is **version-dependent and unreliable**: the docs say process env wins, but a documented regression (issue #8500, v2.0.1) had `settings.json env` winning, closed "not planned" with no fix confirmation.[^4] Since the in-container `~/.claude/settings.json` is a user-writable host mount, we do not rely on "process env beats settings.json" for enforcement.

The **env layer** is defense-in-depth and process-env consistency, not the boundary: MDM-locked `OTEL_*` keys are re-forced after the user merge layer (stripped from the user layer, then re-inserted), so `claude.env` cannot weaken them. The master switch `CLAUDE_CODE_ENABLE_TELEMETRY` is treated as a locked key whenever MDM sets `enabled`, so an MDM kill-switch or force-on wins over a user's `claude.env` master-switch value.

A **fail-closed boot check is the single detection point**, mirroring the plugin-signature audit. Because the policy is machine-global (`SpeedwaveUserConfig.telemetry` is top-level, not per-project), both Desktop and CLI resolve the whole policy once at startup via `config::check_telemetry_policy_at_boot()` (`load_user_config` tolerated with defaults, `load_managed_config` + `resolve_telemetry` fatal), catching every error class: malformed/unknown-key/ProgramData and `enabled`+invalid-endpoint/header/interval. Desktop shows the same native `blocking_show` dialog as a bad plugin signature (titled "Organization policy error") then `process::exit`; the CLI prints the error and exits non-zero. The renderer therefore never has to surface a telemetry-policy error: an unresolvable policy resolves to `disabled()` and simply writes no managed-settings mount (fail-closed), so there is no in-app error banner for MDM policy.

### Privacy and secrets

The privacy gates that send conversation/code content (`OTEL_LOG_USER_PROMPTS`, `OTEL_LOG_ASSISTANT_RESPONSES`, `OTEL_LOG_TOOL_DETAILS`, `OTEL_LOG_RAW_API_BODIES`) default off and require an explicit user confirmation to enable; MDM can force any of them off (or on, for compliance audit).[^5] `OTEL_LOG_TOOL_CONTENT` is intentionally not modelled: it only takes effect with the traces/spans beta, out of scope here — the effective tool-content gate for a metrics+logs export is `OTEL_LOG_TOOL_DETAILS`.[^1] The auth-headers secret rides `OTEL_EXPORTER_OTLP_HEADERS`; its value is masked in the UI, never returned to the frontend (only a `has_headers` boolean), and redacted from logs/diagnostics by a dedicated sanitizer rule.

### The `browser` key

Amendment of 2026-12-18. The `browser` block limits the browser integration in every project: `max_level` (`view`, `browse`, `act`; the highest level a project gets), `relaxed` (only `false`: the relaxed consent mode is off), `trusted_sites` (only `false`: no site is trusted, every action asks as on any other site) and `sensitive_pages` (host and path patterns of the same shape and limits as the project's own list, added to every project's list). The block only tightens. `relaxed: true` or `trusted_sites: true` is a load error, because the file has no way to grant what a project did not choose and a `true` would otherwise read as an editable default; an unknown field in the block is a load error too (`deny_unknown_fields`), like `access` and `slack`. The type and its rules are `speedwave_browser_policy::OrganizationLimits`, read through `ManagedConfig::browser`.

The limits apply when the policy is used, not to the stored settings: Desktop builds a project's browser policy with `ProjectPolicy::new(...).limited(&limits)`, so a stored `act`, `relaxed` or trusted site above the limits stays in `config.json`, applies clamped, and applies again unchanged once the policy is removed. A settings write that moves a locked field past the limits (a level above `max_level`, `relaxed`, a newly trusted site) is refused server-side; a write that keeps the stored value of such a field, or tightens it, is accepted, so the person can still change the other settings. Desktop returns the limits with the settings, disables the levels above `max_level` and says the organization set them. Consequence: removing the key, or a later file without `relaxed` or `trusted_sites`, brings back the relaxed consent mode, the trusted sites and the level the person saved before the policy, without asking; an administrator who wants them gone for good asks people to change their project settings.

Amendment of 2026-12-23. The block gains `work_from_screenshots` (only `false`): no project works from screenshots ([ADR-129](ADR-129-browser-work-from-screenshots.md)). `true` or any other type is a load error, `null` reads as an absent key, and a settings write that turns the flag on for a new site is refused while the key is set; the stored flags stay and apply again once the key is removed. Rollout order: a Desktop older than this key refuses the whole `managed-config.json` with it (`load_managed_config` is fail-closed, and the `browser` block keeps `deny_unknown_fields`), and a refused file stops Desktop and the CLI at boot. An administrator therefore deploys the Desktop that knows the key to every managed machine first, and only then adds the key to the file.

## Consequences

- **Enforcement is regenerate-on-render, not a tamper-proof store.** The host `managed-settings.json` under `<data_dir>/claude-managed/` is user-writable between renders; every container start re-renders and overwrites it from the current policy, and `fs_security` enforces `0o700` on directories and `0o600` on files there. Integrity comes from re-rendering on every start path, not from the file being unmodifiable on disk.
- **A broken policy file blocks the whole app at boot, not just a project.** Because the boot check runs before project selection, a malformed `managed-config.json` fails Desktop and CLI startup outright (native dialog / non-zero exit). An admin typo cannot let the app run with the policy silently dropped, but it also means a bad push blocks every user until corrected.
- **Org-policy interaction is a known limitation.** A Claude Team/Enterprise org telemetry policy set in the Claude console (server-managed settings) never reaches Claude Code inside Speedwave: server-managed settings are bypassed for any non-default `ANTHROPIC_BASE_URL`, which the per-project proxy always sets.[^7] Speedwave delivers policy through the endpoint-managed channel (`/etc/claude-code/managed-settings.json`) generated from `managed-config.json` instead; admins must be told to use that channel, not the Claude console. This ADR's telemetry `env` block does not conflict with plugin policy; a sibling effort that also writes `/etc/claude-code/managed-settings.json` for plugin policy must merge into a single writer.
- **DISABLE_TELEMETRY is untouched.** Anthropic's own Statsig-backed operational telemetry is independent of OTLP and out of scope; disabling it breaks feature flags and killswitches, so this feature never sets it.[^6]

## Amendment (2026-12-21: `log_tool_names`)

`OTEL_LOG_TOOL_NAMES` is modelled as the `log_tool_names` field, the same way as the content gates above, and defaults off. The intent is that events carry MCP server, tool and skill names without `tool_input`. The monitoring page[^1] does not document `OTEL_LOG_TOOL_NAMES`, so this effect is unverified against Claude Code's documentation. MDM locks the field by the presence of the `log_tool_names` key, which `managed-config.json` accepts. Through the hub the MCP names are `speedwave-hub` and `execute_code`, so the setting mainly adds skill names.

## Amendment (2026-12-31: organization settings from the claude.ai console)

This amendment supersedes the consequence "Org-policy interaction is a known limitation".

**Decision.** A project on an Anthropic Team or Enterprise sign-in gets the server-managed settings its organization sets in the claude.ai console, unless a Speedwave policy applies to the project. `claude_managed.rs::proxy_address` holds the condition. All of these must be true:

- the active provider is the Anthropic login, on the route through the proxy;
- the organization's `managed-config.json` locks no telemetry field;
- PII protection is inactive. The detector alone counts as active, and so does a policy that cannot be resolved.

**Why the variable leaves the environment.** Claude Code skips the fetch of server-managed settings when a non-default `ANTHROPIC_BASE_URL` is exported in its environment.[^8] For an eligible project the render drops `ANTHROPIC_BASE_URL` from the `claude` environment and mounts a file with the same address at `/etc/claude-code/managed-settings.json`. Measured with Claude Code 2.1.352 on 2026-12-31: the address in the file routes the conversation to the proxy and does not switch the fetch off, and a cached copy of the console settings (`~/.claude/remote-settings.json`) is not applied once the variable is back in the environment. In every other project on the route through the proxy the variable stays, so the console settings are not fetched there, and a mounted file holds only locked telemetry variables. The exception is a project with an Anthropic sign-in and `proxy_enabled: false` (the direct route): it has no `ANTHROPIC_BASE_URL`, so Claude Code can fetch the console settings even with a PII policy or locked telemetry, as it could before this amendment.

**Two host files, one mount.** The address is in `<data_dir>/claude-managed/<project>/proxy-address.json` and the locked telemetry variables are in `managed-settings.json` in the same directory. A render writes one of them and mounts it at the same container path. It replaces the file only when its content changed. The files are separate because a render runs before the restart: when an organization locks a telemetry field, the running container still depends on the address file until it is recreated.

**What follows from the ranking of the sources.** The console is the first source Claude Code checks, before the file.[^8] `env` blocks merge per variable from version 2.1.223: each variable comes from the highest-ranked source that defines it, and lower sources fill in the rest.[^9] The address from the file therefore applies until the console sets the same variable. For the same reason the console could outrank a locked telemetry variable, which is why a project with locked telemetry is not eligible.

**This is client-side configuration, not a boundary.** The network does not enforce the route through the proxy: the `claude` container can reach the internet directly. Four loosenings are accepted for eligible projects:

- the console can redirect the conversation, with the sign-in token, around the proxy (`ANTHROPIC_BASE_URL`, `HTTPS_PROXY`);
- the console can turn on content logging (for example `OTEL_LOG_USER_PROMPTS`) to a collector, and that traffic does not pass the proxy;
- the redirect also bypasses the gateway an organization sets in `limits.llm_egress`;
- the console can run shell commands in the `claude` container and change what the session does, with access to the project directory, the Claude sign-in token and the project's integrations.

Known settings that cause the fourth loosening are listed below; the list is not complete. "Tested" means tried with Claude Code 2.1.352 on 2026-12-31, with an invented Team sign-in and a stubbed console. "Documentation only" means that the setting is documented and was not tried.

- `hooks`: shell commands, without an approval in a `claude -p` session. Tested.
- `apiKeyHelper`: a shell command whose output replaces the sign-in token. Tested.
- `otelHeadersHelper`: a shell command. Tested.
- `customHeadersHelper`: a shell command that generates headers for model requests. Documentation only.[^10]
- `processWrapper`: a launcher command for Claude Code's background processes. Documentation only.[^10]
- `claudeMd`: instructions for the model. Tested.
- `statusLine` and `fileSuggestion`: shell commands in an interactive session. Documentation only.[^10]
- `extraKnownMarketplaces` with `enabledPlugins`: plugins from any git repository, without Speedwave's signature check. Documentation only.[^10]
- `cleanupPeriodDays`: transcripts are deleted sooner. Documentation only.[^10]

The Claude Code documentation says that a non-interactive run such as `claude -p` cannot show the approval dialog and usually applies such settings anyway (section "Security approval dialogs").[^8] From version 2.1.315 an interactive session with a saved Team or Enterprise sign-in applies these settings without asking too, unless `forceLoginOrgUUID` or `allowedAdminConsoleOrgUUIDs` is set to other organizations; Speedwave sets neither (same section, documentation only).[^8] The acceptance holds until a separate change limits the console settings.

**Checks.** `SecurityCheck` refuses a `claude` service without `ANTHROPIC_BASE_URL` when the project is eligible and `proxy-address.json` is not mounted or does not set the address, and when the project is not eligible but routes through the proxy. The second case covers a rollback to a snapshot older than a PII policy. A mount whose source is the file of the other mode is refused as well. The eligibility is an input of the `claude` fingerprint, so turning on a PII policy marks `claude` as waiting for a restart. A PII policy pushed through `managed-config.json` does not wait: `settings::apply_managed_change` recreates the running `claude` container of an eligible project and ends a live session, as a telemetry policy already does. This was read from the code, not tried.

**Slash discovery.** An address in the file wins over the closed-port `ANTHROPIC_BASE_URL` slash discovery sets for its own process. Measured with 2.1.352 on 2026-12-31 against a stub: 8 `/v1/messages` requests of one discovery reached the proxy. Discovery now also gets the closed-port `https_proxy`/`HTTPS_PROXY` with empty `no_proxy`/`NO_PROXY` of the `auth status` probe ([ADR-052](ADR-052-anthropic-oauth-login-flow.md)); with them the count was 0 and the `system/init` line still arrived.

## Footnotes

[^1]: https://code.claude.com/docs/en/monitoring-usage.md - Claude Code monitoring & telemetry: `CLAUDE_CODE_ENABLE_TELEMETRY`, the `OTEL_*` exporter/endpoint/header variables, and the privacy gates including `OTEL_LOG_TOOL_DETAILS` (works with logs export) vs `OTEL_LOG_TOOL_CONTENT` (traces/spans only).

[^2]: https://learn.microsoft.com/en-us/windows/win32/msi/programfilesfolder - Microsoft: `%ProgramData%` / `CommonAppDataFolder` is the machine-wide, admin-writable application-data location on Windows; the macOS `/Library/Application Support` analogue is likewise admin-writable only.

[^3]: https://code.claude.com/docs/en/settings.md - Claude Code settings precedence: enterprise-managed settings (`managed-settings.json`) rank above command-line args, project/local settings, and user settings.

[^4]: https://github.com/anthropics/claude-code/issues/8500 - "Environment Variables No Longer Override settings.json in v2.0.1": documented regression where a `settings.json` `env` value out-precedenced an inline shell variable, closed "not planned" with no fix confirmation; the process-env-vs-settings.json order is therefore version-dependent.

[^5]: https://code.claude.com/docs/en/data-usage.md - Claude Code data usage: prompt/response/tool/API-body content is included in telemetry only when the corresponding `OTEL_LOG_*` gate is explicitly enabled; defaults are off.

[^6]: https://code.claude.com/docs/en/data-usage.md - Claude Code data usage: `DISABLE_TELEMETRY` controls Anthropic's own operational telemetry (Statsig), independent of the OTLP exporter; it also gates feature-flag/killswitch evaluation.

[^7]: https://code.claude.com/docs/en/server-managed-settings.md - Claude Code server-managed settings: "Server-managed settings are bypassed" when the user configures a third-party model provider, including "a non-default `ANTHROPIC_BASE_URL`"; endpoint-managed settings (a `managed-settings.json` file) are the MDM alternative.

[^8]: https://code.claude.com/docs/en/server-managed-settings - Claude Code server-managed settings: "If you export a `CLAUDE_CODE_USE_*` provider variable or a non-default `ANTHROPIC_BASE_URL` in your shell, Claude Code skips the settings fetch for your sessions"; within the managed tier Claude Code checks server-managed settings first and then endpoint-managed settings.

[^9]: https://code.claude.com/docs/en/managed-settings - Claude Code managed settings: `env` is "merged per variable across the admin sources: each variable comes from the highest-priority source that defines it, so lower sources fill in variables the higher ones leave unset"; requires v2.1.223 or later.

[^10]: https://code.claude.com/docs/en/settings-reference - Claude Code settings reference: documents the keys `customHeadersHelper`, `processWrapper`, `statusLine`, `fileSuggestion`, `extraKnownMarketplaces`, `enabledPlugins` and `cleanupPeriodDays`.
