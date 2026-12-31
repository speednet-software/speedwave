# Telemetry (OTLP)

Speedwave can send the in-container Claude Code's OpenTelemetry (OTLP) telemetry to a collector you choose. A user configures it in **Settings → Telemetry**, a section that is shown only when the `telemetry_settings` flag is on in **Settings → Experimental features**; an organization can force or lock the settings via an MDM-deployed file so the user cannot change them.

## User self-service

In **Settings → Telemetry**:

1. Turn on the **Send telemetry** toggle ("Send Speedwave usage telemetry to your own OpenTelemetry (OTLP) collector.").
2. Set the **collector endpoint** (e.g. `https://collector.example.com:4318`) and **protocol** (gRPC / HTTP-protobuf / HTTP-JSON).
3. Optionally set **auth headers** (e.g. `Authorization=Bearer <token>`). The value is masked and stays on your machine.
4. Use **Test connection** to check the collector is reachable from this host.

The **Privacy (advanced)** group controls whether conversation and code content is included. All four gates are off by default and turning one on requires an explicit confirmation, because it sends the content of your prompts, the assistant's responses, tool details, or raw API bodies to the collector.

## Organization enforcement (MDM)

### Claude Team and Enterprise: settings from the claude.ai console

Settings an owner sets in the claude.ai console (**Organization settings > Claude Code > Managed settings**), telemetry included, reach Claude Code inside Speedwave in a project that meets all of these conditions:

- The project uses the Anthropic sign-in with a Team or Enterprise account. A project with an API key, a local model or OpenRouter does not qualify.
- The organization's Speedwave `managed-config.json` sets no telemetry field.
- The project has no PII policy and no PII detector turned on.

In any other project Speedwave's own policy wins: Claude Code does not fetch the console settings, and telemetry is enforced only through `managed-config.json` below. A change that moves a project across these conditions, such as turning on a PII policy, takes effect after the restart that **Apply** starts.

Some console settings stop a session from starting or working. When Claude Code reports one, Speedwave shows its message unchanged:

- A setting that disables bypass-permissions mode. Speedwave starts Claude Code with `--dangerously-skip-permissions`.
- A list of allowed models that does not contain the chosen model.
- A failed fetch of the console settings at start.
- An `env` that sets `ANTHROPIC_CUSTOM_HEADERS`. It replaces the header with which Speedwave's proxy recognises the session, and the proxy then refuses every request with 401.
- A list of MCP servers that leaves out or denies Speedwave's hub: `allowedMcpServers` without an entry for `speedwave-hub`, or `deniedMcpServers` with one. Every integration reaches Claude Code through this one server, so the session starts without any integration. An allowlist with `serverUrl` entries has to match the hub by URL; its name is not enough there ([Claude Code documentation](https://code.claude.com/docs/en/managed-mcp)).

If the console sets `ANTHROPIC_BASE_URL` or `HTTPS_PROXY`, the conversation can go around Speedwave's proxy. The console can also turn on sending the content of the conversation to the telemetry collector. Speedwave does not block either of these yet.

### Settings from `managed-config.json`

An administrator can force any subset of the telemetry settings by deploying a `managed-config.json` to a machine-wide, admin-only location:

- macOS: `/Library/Application Support/Speedwave/managed-config.json`
- Windows: `%ProgramData%\Speedwave\managed-config.json`

The telemetry fields go under `machine.telemetry`, the part of the file that sets fields of the machine `settings.json`. See [Settings files](settings.md) for the other parts of the file.

**Presence is the lock:** any field the file sets becomes read-only for the user (shown as "managed by your organization") and overrides the value in the user's machine `settings.json`. Omit a field to leave it user-editable. A key at the top level of the file other than `machine`, `projects` and `limits` is ignored with a log warning; a file in the earlier syntax (with `telemetry` at the top level) therefore enforces nothing until it is redeployed in the syntax below.

There is no check at startup. The policy is validated when the settings are loaded:

- A `managed-config.json` that is not valid JSON, has a value of the wrong type or has an unknown field inside `machine.telemetry` makes every settings read fail with an error that names the file and the position. Speedwave fails closed: it does not fall back to the user's values or to defaults.
- A file that is valid but cannot be resolved into a telemetry configuration (for example `enabled: true` without a valid endpoint, or an endpoint that URL validation rejects) is logged as an error, and telemetry runs disabled for that run. The rest of Speedwave starts.

A bad push of a malformed file therefore stops project start on every machine it reaches, so validate the file against `docs/schema/managed-config.schema.json` before deploying it.

### Example: force a corporate collector, disable content logging

```json
{
  "machine": {
    "telemetry": {
      "enabled": true,
      "endpoint": "https://otel.corp.example.com:4318",
      "protocol": "http/protobuf",
      "export_metrics": true,
      "export_logs": true,
      "headers": "Authorization=Bearer corp-collector-token",
      "log_user_prompts": false,
      "log_assistant_responses": false,
      "log_tool_details": false,
      "log_raw_api_bodies": false,
      "log_tool_names": false
    }
  }
}
```

### Example: kill-switch (no telemetry, and the user can't turn it on)

```json
{
  "machine": {
    "telemetry": {
      "enabled": false
    }
  }
}
```

With the kill-switch the whole Telemetry section collapses to a locked banner (`data-testid="telemetry-killswitch"`) reading "Managed by your organization — telemetry cannot be changed here." No editable controls are shown.

### Fields

Every field of `machine.telemetry` is optional; omit it to leave it user-editable.

| Field                                                                                      | Meaning                                         |
| ------------------------------------------------------------------------------------------ | ----------------------------------------------- |
| `enabled`                                                                                  | Master switch. `false` is the kill-switch.      |
| `endpoint`                                                                                 | OTLP collector URL.                             |
| `protocol`                                                                                 | `grpc` \| `http/protobuf` \| `http/json`.       |
| `export_metrics` / `export_logs`                                                           | Which signals to export.                        |
| `headers`                                                                                  | Collector auth headers (`Key=Value,…`).         |
| `resource_attributes`                                                                      | Custom attributes (`key=value,…`).              |
| `include_account_uuid`                                                                     | Include the account UUID in metrics.            |
| `log_user_prompts` / `log_assistant_responses` / `log_tool_details` / `log_raw_api_bodies` | Content privacy gates (default off).            |
| `log_tool_names`                                                                           | MCP server, tool and skill names (default off). |
| `metric_export_interval_ms` / `logs_export_interval_ms`                                    | Export intervals in milliseconds.               |

`log_tool_names` adds names only, without tool input. Through the hub, the MCP names are `speedwave-hub` and `execute_code`, so the setting mainly adds skill names.

Design and enforcement details: [ADR-076](../adr/ADR-076-mdm-enforceable-otlp-telemetry.md).
