# ADR-146: LLM configurations and the default pair

> **Status:** Proposed
> **Date:** 2026-12-31
> **Context:** A project held its LLM setup as `claude.llm`: a list of providers, one active pointer and a model per provider (ADR-073). The key says whose setup it is: Claude Code's. With harness plugins (ADR-143) and the Responses format in the proxy (ADR-145) the setup has to say which harness runs which model on which credential, a person must be able to hold several credentials at once, and the CLI must start the same pair as Desktop. This ADR records the data model, the compatibility rule, the selection that Desktop and the CLI share, and what stays out of this change.

## Decision

1. **A configuration is an entry with a unique id.** `crates/llm-config` (`Configuration`) holds the id (a plugin-grade slug, also the proxy route prefix and the name segment of the stored key), a kind, a display name and the kind's fields (address, model, context window, `has_api_key` and `has_custom_headers` flags). A key value is never a field: it lives in the secret store as `llm.<id>_api_key` (invariant 3 of `.claude/rules/local-llm.md`). Desktop receives presence flags only.

2. **The section is neutral and top-level.** The `llm` section of the project's `settings.json` (`settings/llm.rs::LlmSettings`) holds `configurations`, the default pair and `proxy_enabled`. It replaces `claude.llm`. On read, `settings/llm.rs::lift_legacy_llm` turns a `claude.llm` of schema v3 (`providers`, `active`) into configurations and a default pair with the Claude Code harness (`migration.rs::migrate_providers`); older schemas go through `migrate_llm` first. The old field is read once and never written. A repository `.speedwave.json` still cannot set configurations or the pair; it may suggest `claude.llm.model` only (invariant 4).

3. **Kinds come from a registry, compatibility from manifests.** `Kind` has six values: Anthropic subscription (`anthropic_oauth`), Anthropic API key, local server, OpenRouter, ChatGPT subscription (`chatgpt_oauth`) and OpenAI API key. Each kind states its menu group (subscription, API key, own server), its access class, its wire format and, for a subscription, the one harness slug that owns it. A harness is described by what its manifest declares (`model_access`, `wire_formats`; `HarnessDescription`). `HarnessDescription::accepts` is the single rule: the access class and the wire format are accepted, and a subscription kind additionally needs the preinstalled, trusted plugin of its owner. The list "works with", the "add configuration" menu and the model filter in the chat all call it. A kind that no enabled harness accepts is not offered. A harness marked experimental is enabled only while `experimental_harnesses` is on (`feature_flags.rs`), so with the flag off only Claude Code kinds appear.

4. **A subscription is bound to its harness plugin, not to a name.** An Anthropic subscription never reaches Codex or OpenCode, and a ChatGPT subscription reaches only the preinstalled Codex. The proxy route that forwards a subscription header is rendered only for a trusted harness (ADR-143, decision 4); the compatibility rule above repeats the same bound for the UI, so a screen cannot offer what the renderer refuses.

5. **One entry per kind is a validation rule.** `validation.rs::Rules::CURRENT` sets `one_entry_per_kind`, and `validate` rejects a second entry of a kind with `DuplicateKind`. Ids are unique across kinds (`DuplicateId`), names are checked, and a default pair must name an existing configuration. Nothing else assumes the limit: ids are generated from a kind stem and a counter (`Configuration::unused_id`), the migration keeps every entry it finds, and the screen lists entries without grouping by kind. Lifting the limit is a change of `Rules::CURRENT` and of the menu's disabled state.

6. **The default pair names a harness, a model and a configuration.** `DefaultPair` holds the harness slug, the model (or none for the account default) and the configuration id. The model alone is ambiguous when two configurations offer it, so the pair stores the configuration. The pair is the only thing new chat tabs and `speedwave` start from. A selection that starts a session (`llm_selection.rs`) resolves a harness and a model against the listed pairs (`selection.rs::Pairs::resolve`); a model offered by several configurations is written `model@configuration`, and without the suffix the call fails with the candidates listed.

7. **ChatGPT and OpenAI key kinds render Responses routes.** `compose/proxy.rs::responses_routes` renders, for each configuration of these two kinds that a registered harness accepts, a route with `format` `responses` and the configuration id as `prefix`. A ChatGPT route is `auth: "passthrough"` to `https://chatgpt.com/backend-api/codex`, the base URL Codex uses for ChatGPT sign-in[^1]; an OpenAI key route is a bearer swap of `SPW_KEY_<ID>` to `https://api.openai.com/v1`. The proxy appends `/responses` (ADR-145, decision 3), and the base URL of a harness is `http://proxy:4000/r/<id>/v1`. A checked-in JSON fixture (`containers/proxy/tests/fixtures/responses-routes.json`) ties the two sides: a runtime test requires the renderer to produce it byte for byte, and a proxy test parses it with `Config::load_from`.

8. **The CLI starts the default pair and can start another once.** `speedwave` starts the default pair. `speedwave --harness <name> --model <model>[@<configuration>]` starts another model of the configuration the running project is applied with, for that session only, and leaves the default alone. A pair of any other configuration is refused with `NotApplied`, because the stack runs on one configuration at a time and the CLI does not re-apply it; the refusal says to make that pair the default and apply. Desktop differs: choosing another configuration in the composer rewrites the default and re-applies. `speedwave default` shows the pair, `speedwave default set <harness> <model>` writes it (the write behind "Default for new chats" in Desktop), `speedwave default list` prints the pairs that can be set. A harness that is behind `experimental_harnesses` is refused while the flag is off, and the error names the setting.

9. **Desktop shows configurations and pairs.** The project tab "LLM configurations" lists entries with status, "works with" and the actions of their kind, an "add configuration" menu grouped by `KindGroup`, and "Default for new chats". The composer has a harness button (hidden while the flag is off) and a model button that lists the models of configurations compatible with the harness, with the configuration name beside each. Changing the harness starts a new conversation in the tab and asks first when the tab has messages. A conversation keeps the harness and model it started with (ADR-143, decision 5).

## Not done in this change

- Configurations and secrets shared across projects. The data model keeps a per-project list; a global list is a later direction and would be read beside it.
- A login through a callback and the ChatGPT sign-in window. A ChatGPT subscription is listed with its status, and its sign-in action uses the login command of the harness manifest where one exists.
- A connection test for ChatGPT and for an OpenAI key. The two kinds have no host-side test (`llm_configurations_cmd.rs::test_llm_configuration` runs the probe for a server the user runs and for OpenRouter only).
- Data about plugins that work only partly with a harness (a "partial" pill).
- More than one entry per kind (decision 5).

## Alternatives rejected

- **Keep `claude.llm` and add a harness field to each provider.** The section's name and the single active pointer stay Claude Code's, and a second harness would read a key that says otherwise.
- **Store only the model in the default.** Two configurations that offer the same model name could not be told apart; the pair would resolve differently after a second configuration is added.
- **Enforce one entry per kind in the data model.** A later change would need a migration of ids and of the screen; as a validation rule it is one constant.

## Consequences

- Supersedes in part ADR-011: the `claude.llm.*` fields (`provider`, `model`, `base_url`, `context_tokens`) are no longer the home of the LLM setup; only `claude.llm.model` of a repository file is still read. Supersedes in part ADR-073: "Provider model (config schema v3)", the list of providers with one active pointer, is the input of the migration and is no longer written. Supersedes in part ADR-088: the Settings screen that held the model-bearing provider form (`LlmProviderComponent`) is replaced by the configurations screen; the composer decisions of that ADR hold.
- The proxy configuration gains routes by configuration id for the two OpenAI kinds; the Anthropic routes are rendered as before.
- A `proxy.json` field or enum rename in the proxy fails the fixture test of the runtime or of the proxy, whichever side moved.

[^1]: OpenAI Codex, `codex-rs/model-provider-info/src/lib.rs`: `CHATGPT_CODEX_BASE_URL` is `https://chatgpt.com/backend-api/codex`. <https://github.com/openai/codex/blob/main/codex-rs/model-provider-info/src/lib.rs>
