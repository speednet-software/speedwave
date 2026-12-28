# ADR-120: Slack message footer setting and the `slack.message_footer` MDM key

> **Status:** Superseded in part by [ADR-129](ADR-129-settings-files-and-the-merge-with-the-managed-config.md): the top-level `slack.message_footer` key of the managed config became `projects.integrations.slack_message_footer`
> **Date:** 2026-12-07
> **Context:** RM-86958. Messages the agent sends in Slack look like the user typed them. The Slack worker now adds a grey footer "Sent using Speedwave" under them. This ADR records where the on/off setting lives and how an organization forces it.

## Context

- The Slack worker reads `message_footer.json` from its token directory on every send. A missing, unreadable or malformed file means the footer is on (`mcp-servers/slack/src/message-settings.ts`).
- `features.json` (ADR-071 point 12) does not fit: its features are opt-in, backed by extra scopes, and off by default. The footer is on by default and needs no scope.
- Organization policy is carried by `ManagedConfig` and the presence of a key is the lock (ADR-076, `.claude/rules/managed-policy-config.md`).

## Decision

1. **The user's choice is stored per project in `config.json`.** `IntegrationsConfig::slack_message_footer: Option<bool>`, absent means on. A separate field of the integrations entry keeps `IntegrationConfig`, which every service shares, unchanged.
2. **One rule computes the effective value.** `crates/speedwave-runtime/src/message_footer.rs`: the MDM value when set, else the user's choice, else on. `locked` is true when MDM sets the key.
3. **MDM key `slack.message_footer` (`ManagedSlackConfig`, `deny_unknown_fields`).** It forces the value in both directions and overrides the user's choice in all projects. Presence is the lock; there is no `locked` flag.
4. **Desktop writes the effective value to `message_footer.json`** (`consts::SLACK_MESSAGE_FOOTER_FILE`, `{"enabled": bool}`, written with `oauth_flow::save_credential_file`) in the Slack token directory at every Slack sign-in, every toggle and every Desktop start (for each project where Slack is connected, as `is_service_configured_in` decides, so a disconnected project gets no file back; a project that fails is logged and skipped). The toggle also restages the container secrets so a running worker sees the file. The file holds no secret, is listed in `credential_files` so a disconnect removes it, and is listed in `VOLATILE_CREDENTIAL_FILES` so a toggle does not recreate the worker.
5. **Tauri commands `get_slack_message_footer` and `set_slack_message_footer`.** The set command refuses a change while MDM locks the value.

## Consequences

- A changed MDM value reaches the file at the next Desktop start, Slack sign-in or toggle. A container that is already running reads it after its secrets are restaged, which every container start does; Desktop start does not restage a running project.
- A Speedwave version that does not know the `slack` key rejects the whole `managed-config.json` (`deny_unknown_fields` on `ManagedConfig`) and does not start. An admin adds `slack` only after Speedwave is updated on all machines.
- If `message_footer.json` is removed or damaged, the footer is on, which is the direction that marks the message as agent-made.
