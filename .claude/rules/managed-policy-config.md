# Managed (MDM/org) Policy Config

Speedwave supports organization-forced policy that a user cannot bypass. Today this drives OTLP telemetry (`telemetry`), the PII policy (`pii_policy`: `forced_policies` for policy ids) and the global read-only mode (`access`: `{"read_only": true}`) and the footer under agent messages in Slack (`slack`: `{"message_footer": true|false}`); the mechanism is general, reuse it for any future org policy rather than inventing a second channel.

## Where the policy lives

An admin/MDM writes a system-level `managed-config.json` at an admin-only location:

- macOS: `/Library/Application Support/Speedwave/managed-config.json`
- Windows: `<ProgramData>\Speedwave\managed-config.json` — resolve ProgramData via `SHGetKnownFolderPath(FOLDERID_ProgramData)`, never the `%ProgramData%` env var (a user process can spoof it to hide the policy) and never a hardcoded `C:\ProgramData`.

Path literals (`Speedwave`, `managed-config.json`) are consts in `consts.rs` (`MANAGED_CONFIG_VENDOR_DIR`, `MANAGED_CONFIG_FILE`); the loader is `managed_config::load_managed_config`. Reading is **fail-closed**: absent file → `None` (zero behavior change), malformed file OR an unresolvable ProgramData path → hard error. An org policy must never silently vanish on an admin typo or a spoofed env var.

## Presence is the lock

There is no separate `locked` flag. Any field the MDM file sets is authoritative and the user cannot override it; to leave a field user-editable, the MDM omits it. This is because the merge always gives MDM precedence — a `locked:false` "editable default" would let the UI show an edit the runtime ignores. The merge order for a lockable value is: compiled default → user config → MDM (highest). Only MDM-set keys are re-forced over the user layer.

## The `access` key (read-only mode)

`access.read_only: true` forces the project's global read-only mode on for every project (ADR-108). Presence is the lock: Desktop shows the switch on and disabled with "Set by your organization", and `access_policy::set_read_only` refuses a change server-side. `read_only: false` is a load error, because the file has no way to force the mode off and a `false` would otherwise read as an editable default. Composition is in Rust (`speedwave_access_policy::compose_access_policy`: MDM, then the project's global switch, then per-service modes; the most restrictive wins; the per-service modes are the `access` field of the integration entries in the user config, which MDM does not set) and the hub receives only the result in `access.json` and the proxy in `proxy.json`. The key adds no mount and no `SecurityCheck` rule.

## The `slack` key (message footer)

`slack.message_footer` forces the footer under agent messages in Slack on or off in every project, in both directions like `telemetry.enabled` (ADR-120). Presence is the lock: Desktop shows the checkbox disabled with "Set by your organization", and `message_footer::set_message_footer` refuses a change server-side. The rule is `message_footer::message_footer_state` (MDM, then the user's `slack_message_footer`, then on). Desktop writes the result to `message_footer.json` in the Slack token dir at every Slack sign-in and every toggle, so a changed MDM value reaches the worker at the next sign-in or toggle, not at Desktop start. The key adds no mount and no `SecurityCheck` rule.

`ManagedSlackConfig` has `deny_unknown_fields` like every MDM struct, and so has `ManagedConfig`: a Speedwave version that does not know `slack` rejects the whole file and does not start. An admin adds `slack` only after Speedwave is updated on all machines.

## Enforcement is two layers (one load-bearing), gated by a boot check

1. **Native Claude Code `managed-settings.json` (the hard control).** When MDM locks anything, generate `/etc/claude-code/managed-settings.json` (host source under `<data_dir>/claude-managed/<project>/`, mounted `:ro`). Claude Code reads it at the highest precedence — above process env AND user `settings.json` — in every version. Because the container is `read_only` + `no-new-privileges` + `cap_drop: ALL` running as UID 1000, a `:ro` mount of a host-owned file cannot be edited, remounted, or out-precedenced from inside. This is the boundary. A `SecurityCheck` rule (`ManagedSettingsMount`) enforces `:ro`, the exact target path, and the exact host source — a `:rw` mount or a source outside `claude-managed/` hard-fails at start; a path-resolution failure while computing the expected source also hard-fails (never treated as absent). When the caller's `SecurityExpectedPaths` carries the current resolved policy's lock state (`with_telemetry_locked`), the mount becomes REQUIRED, not merely validated if present — a compose render that drops the mount while MDM policy locks telemetry hard-fails the same gate, closing the gap where a stale snapshot or a future renderer regression could silently degrade to the process-env layer only.
2. **The process-env layer is defense-in-depth only.** MDM-locked keys are re-forced after the user merge layer (stripped from the user layer, then re-inserted) so `claude.env` cannot weaken them, and the master switch is a locked key whenever MDM sets the enable flag. Do NOT rely on process-env-beats-`settings.json`: that precedence is version-dependent in Claude Code and the in-container `~/.claude/settings.json` is a user-writable host mount.

An **invalid policy is caught once, at boot.** Desktop and CLI call `config::check_telemetry_policy_at_boot()` at startup, which resolves the full global policy (`load_user_config` tolerated with defaults, `load_managed_config` fatal). Every MDM-implicated error class hard-stops the process the same way a bad plugin signature does (native `blocking_show` dialog "Organization policy error" + exit on Desktop; stderr + non-zero exit on CLI): a malformed managed file, an MDM-set endpoint rejected by URL validation, or MDM forcing telemetry on without a resolvable endpoint. An org policy must never silently vanish. One deliberate user-layer degradation: an OTLP endpoint set only in the user config that URL validation rejects (for example a stored endpoint reclassified when the validator tightened, such as 198.18.0.0/15 or 169.254.0.0/16) writes a `log::error` naming the endpoint and the block reason, resolves telemetry to disabled, and lets boot proceed. `resolve_telemetry` itself stays strict, so the Desktop save/update path still rejects the same endpoint; other pure user-layer errors (enabled without an endpoint, control characters in headers, zero export interval) remain fatal at boot. Because the policy is global, this is the single detection point: the renderer never surfaces a telemetry-policy error (an unresolvable policy resolves to `disabled()`, no mount). Do NOT add a second in-app error surface for MDM policy.

## Non-negotiables when extending this

- **Integrity is regenerate-on-render, not tamper-proof storage.** The host `managed-settings.json` under `<data_dir>/claude-managed/` is user-writable between renders; every start path re-renders and overwrites it from the current policy, and `fs_security` repairs and checks `claude-managed/` (directories `0o700`, files `0o600`). State this plainly — never claim the on-disk file is unmodifiable.
- **One writer for `/etc/claude-code/managed-settings.json`.** If a second feature needs that file (e.g. plugin policy), merge into a single generator producing one file and one mount — never two writers or two mounts.
- **Secrets never reach the frontend.** A secret carried in a policy value (e.g. an OTLP auth header) is masked in the UI, returned only as a `has_*` boolean over IPC, and redacted by a `log_sanitizer` rule. A locked field is rejected server-side on update, not merely greyed in the UI.
- **Every host→engine path goes through `engine_path::to_engine_path`** (drift-tested); never hand-build the mount source path.
