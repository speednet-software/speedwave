# Settings files

Speedwave keeps its settings in plain JSON files under the data directory (`~/.speedwave` by default). Each file has a JSON Schema generated from the Rust types, so an editor or a deployment pipeline can validate a file before it reaches a machine.

| File                                            | Content                                                                                                                 | Schema                                                                               |
| ----------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| `~/.speedwave/settings.json`                    | Machine settings: the project registry (name and directory), telemetry, UI preferences, the IDE selected for the bridge | [`docs/schema/machine-settings.schema.json`](../schema/machine-settings.schema.json) |
| `~/.speedwave/projects/<project>/settings.json` | Settings of one project: Claude overrides, integrations, plugin settings, PII policy, effort pin, read-only mode        | [`docs/schema/project-settings.schema.json`](../schema/project-settings.schema.json) |
| `managed-config.json` (system location, below)  | What an organization forces or limits                                                                                   | [`docs/schema/managed-config.schema.json`](../schema/managed-config.schema.json)     |

A file that does not exist means defaults. Secrets (API keys, tokens, OAuth credentials) are never stored in these files; they stay in the secret store. The files are readable by the owner only. A person can edit `settings.json` by hand; Speedwave rewrites a file only when a setting changes through the app or the CLI.

The first start after the update moves an existing `~/.speedwave/config.json` into these files.

## Order of layers

For one project, the value of a field comes from the last layer that sets it:

1. Defaults.
2. `.speedwave.json` in the project directory. It can set `claude.env` (without the Anthropic, telemetry and reserved variables), `claude.llm.model` and the `enabled` flags of integrations. It cannot set anything else, so a cloned repository cannot redirect traffic or widen what an integration may do.
3. The project's `settings.json`.
4. `managed-config.json`, part `projects`.

For the machine settings the layers are defaults, `settings.json` and the part `machine` of `managed-config.json`.

Objects merge key by key. A list replaces the whole list of the lower layer.

## Managed config

An administrator deploys `managed-config.json` to an admin-only location:

- macOS: `/Library/Application Support/Speedwave/managed-config.json`
- Windows: `<ProgramData>\Speedwave\managed-config.json`

The file has three parts, all optional:

- `machine`: fields of the machine `settings.json` that the organization sets (`telemetry` and `ui`). The project registry, the default project and the selected IDE cannot be set here.
- `projects`: fields of a project `settings.json`, applied to every project. There are no rules per project name, because a user can rename a project.
- `limits`: constraints that are not values of a settings field: `browser` (the highest level, no relaxed consent, no trusted sites, sensitive pages added to every project) and `llm_egress` (the gateway for the Anthropic route; when it is set, only Anthropic providers remain selectable).

### Locks

A field present in `machine` or `projects` overrides the user's value and is locked: the user cannot change it, and an edit through the app or the CLI is refused with the name of the field. To leave a field to the user, omit it. A list set here, such as `policy.policies`, replaces the user's list as a whole and is locked as one field. In a map such as `claude.env`, only the keys the file sets are locked. A forced PII policy list therefore replaces the user's whole list: policies the user selected are no longer applied, where the earlier syntax added the forced ids to the user's.

`projects.read_only` can only force the mode on: `false` is an error.

### Unknown keys and the old syntax

A key at the top level that is not `machine`, `projects` or `limits` is ignored, and the log names it. This includes the keys of the earlier syntax (`telemetry`, `pii_policy`, `access`, `slack`, `browser`, `llm_egress` at the top level): a file in that syntax stops applying after the update, with no migration. Redeploy it in the syntax below.

An unknown field inside `machine`, `projects` or `limits`, at any depth, is an error that names the key and the file, so a misspelled field cannot leave a locked field open to the user. The keys of a map the user names (`claude.env`, `plugin_settings`, `integrations.plugins`) are not checked.

### Errors

A `managed-config.json` that is not valid JSON, has a value of the wrong type or breaks a rule above is a hard error that names the file and the position. A running stack stays as it is. An invalid telemetry or PII policy of the organization stops the CLI and Desktop at start with the text "Organization policy error". Validate the file against the schema before deploying it.

A project `settings.json` or the machine `settings.json` that is not valid is an error that names the file and the position (line and column). The project does not start and the file is not replaced by defaults.

### Example

```json
{
  "machine": {
    "telemetry": { "enabled": true, "endpoint": "https://collector.example.com:4318" }
  },
  "projects": {
    "read_only": true,
    "policy": { "policies": ["gdpr-art32"] },
    "integrations": { "slack_message_footer": true }
  },
  "limits": {
    "browser": { "max_level": "browse", "relaxed": false },
    "llm_egress": { "anthropic_base_url": "https://llm-gateway.example.com" }
  }
}
```

In this example every user keeps the telemetry fields the file does not set (protocol, headers and the rest), while `enabled` and `endpoint` are locked.
