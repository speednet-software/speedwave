# ADR-121: The `llm_egress` MDM key, the developer policy file and unknown keys in the managed config

> **Status:** Accepted
> **Date:** 2026-12-14
> **Context:** RM-87219. An organization runs a gateway (the Auditor) that every Claude request has to pass. On `dev` the Anthropic route of the project proxy has the fixed address `https://api.anthropic.com` (`crates/speedwave-runtime/src/compose/proxy.rs`), and `ManagedConfig` has no field that changes it. The file the Auditor generates today also carries a block the runtime does not know (`llm_egress` with `claude_env`), which `deny_unknown_fields` on `ManagedConfig` rejects, so Speedwave does not start.

## Context

- The MDM channel is `managed-config.json` (ADR-076). Every MDM struct and `ManagedConfig` reject unknown keys, so a typo fails closed instead of leaving a field user-editable.
- The proxy holds the only route to the Anthropic API. The `claude` container has no Anthropic credential of its own besides the user's login, which the proxy passes through (`containers/proxy/src/forward.rs::outbound_headers`).
- The proxy config `proxy.json` is rendered in memory and staged into the proxy's tmpfs slot only (ADR-115). The `claude` container never mounts it.

## Decision

1. **New MDM block `llm_egress`.** It replaces the base address of the `anthropic` route and adds static headers to every request of that route. Fields: `anthropic_base_url` (required), `headers` (optional map), `project_header` (optional header name that carries the Speedwave project name). The type and its rules are in `crates/speedwave-runtime/src/llm_egress.rs`; `managed_config.rs` reads it, `compose/proxy.rs` renders it.
2. **Validation.** `anthropic_base_url` is a URL with the scheme `https`, without credentials, query or fragment; a trailing `/` is dropped so the proxy's join `<base_url>/v1/messages` never produces `//`. `http` is accepted only in a debug build. A header name must be an HTTP token and must not be one of `host`, `content-length`, `content-type`, `transfer-encoding`, `connection`, `keep-alive`, `te`, `trailer`, `upgrade`, `anthropic-version`, `authorization`, `x-api-key` (case-insensitive); `project_header` follows the same rules. A header value with a control character is refused. Any failure stops startup through the boot check (ADR-076).
3. **Credentials stay in the proxy.** The headers are copied into the `headers` object of the `anthropic` route in `proxy.json`, which only the proxy reads. The user's `authorization` or `x-api-key` header is forwarded unchanged, so the subscription login stays with the user. `LlmEgress` has a `Debug` that prints header names only, it is not `Serialize`, and `log_sanitizer.rs` redacts the content of a `"headers":{...}` object.
4. **Unknown keys.** The top level of the file and the `llm_egress` block ignore an unknown key and log a warning that names the key, never the value. The blocks `telemetry`, `pii_policy`, `access` and `slack` keep `deny_unknown_fields`. This changes the rule of ADR-076 for the top level: a Speedwave version that does not know a new block no longer refuses the file. A typo of a whole block name (`telemetery`) now leaves that block unenforced, with a warning in the log. The owner accepted this on 2026-12-14 because the Auditor generator emits blocks older Speedwave versions do not read.
5. **Policy read at render.** The policy is read when the project config is resolved, so a change of the file applies at the next project start. Live reload is not part of this decision.
6. **Developer file and `http` in a debug build.** A debug build (`cfg!(debug_assertions)`, `make dev`) reads `managed-config-dev.json` from the same directory and does not read `managed-config.json`; a release build reads only `managed-config.json` and refuses `http`. `managed_config::BuildFlavour` carries the choice, and `cfg!(debug_assertions)` is evaluated at one place, `BuildFlavour::current`. This lets a developer test against a local Auditor over `http://` without a machine-wide policy, and keeps a release build from sending the login and the host token over plain `http`.

## Consequences

- The user's login and the host token go to the organization's gateway instead of only `api.anthropic.com`. The mitigations are `https` in release, no `authorization` or `x-api-key` in `headers`, masked values in logs and no path to the frontend or the `claude` container.
- A warning for an unknown key is logged on every call of `load_managed_config`: the boot checks, the PII policy and telemetry resolution, every project resolve and about a dozen Desktop commands.
- A debug build ignores `managed-config.json` entirely, so `make dev` on a managed machine runs without the organization's `access.read_only`, forced PII policies and telemetry. The impact is low because whoever builds a debug binary can change the code.
- A failed load of the policy makes the project's `llm_egress` unusable, and both the render and the secret staging refuse to write a `proxy.json`, so the native route is never staged after a bad file.
- `claude_env` and model limiting, reload on a file change, blocking other providers and `ca_certs` are not decided here.
- Linux does not read the policy file; this does not change.
